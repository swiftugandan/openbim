//! PDF 1.7 output of a [`Drawing`] or multi-page sheet set (spec/cli.md).
//!
//! Coordinates are PDF points (`1 mm = 72/25.4 pt`), y up. Single drawings use [`Frame`] with
//! an identity CTM and optional-content groups (`/OCProperties`) for all eight drawing layers.
//! Text is shaped with `rustybuzz` (plus `unicode-bidi` UAX #9 paragraph reordering for RTL/mixed
//! Arabic text), mapped across the compact built-in technical sans-serif TTF (`DejaVuSans-subset`)
//! and any caller-injected external font buffers, subsetted with `subsetter`, and embedded as
//! `CIDFontType2` (or `CIDFontType0` for CFF OpenType fonts) with `/Identity-H` and `/ToUnicode`
//! CMaps so PDF viewers and `pypdf` extract exact Unicode text.

use std::collections::BTreeMap;
use std::fmt::Write;

use rustybuzz::ttf_parser::{name_id, Face as TtfFace, GlyphId, Tag};
use rustybuzz::{Direction, UnicodeBuffer};
use subsetter::GlyphRemapper;
use unicode_bidi::BidiInfo;

use crate::paper::{dim_marks, num, offset_dim_marks, offset_dim_points, Frame, TEXT};
use crate::{Drawing, Layer, Shape, SymbolPrim, TextAnchor, P2};

/// Points per paper millimetre.
pub const PT: f64 = 72.0 / 25.4;

/// Compact built-in technical sans-serif TrueType font (~154 KB):
/// Latin + Latin Extended-A/B, Greek, Cyrillic, punctuation/fractions/currency,
/// arrows/math/technical CAD symbols (`±°∅×÷−≤≥≈²³½¼¾⅛⅜⅝⅞`), and box/geometric glyphs.
pub const BUILTIN_FONT: &[u8] = include_bytes!("../assets/DejaVuSans-subset.ttf");

/// Validates that `bytes` can be parsed as a TrueType/OpenType font face usable for PDF embedding.
pub fn validate_font(bytes: &[u8]) -> Result<(), String> {
    let face = TtfFace::parse(bytes, 0).map_err(|e| format!("invalid font file: {e}"))?;
    if face.units_per_em() == 0 {
        return Err("invalid font file: units_per_em is 0".into());
    }
    let raw = face.raw_face();
    let has_glyf = raw.table(Tag::from_bytes(b"glyf")).is_some();
    let has_cff = raw.table(Tag::from_bytes(b"CFF ")).is_some();
    if !has_glyf && !has_cff {
        return Err("unsupported font file: expected TrueType (glyf) or OpenType CFF outlines".into());
    }
    if rustybuzz::Face::from_slice(bytes, 0).is_none() {
        return Err("invalid font file: failed to initialize shaper face".into());
    }
    Ok(())
}

/// Internal clickable PDF `/Link` annotation jumping directly to `target_page` via `/Dest`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PdfLink {
    /// Bounding rectangle `[x0, y0, x1, y1]` in PDF points (y up).
    pub rect: [f64; 4],
    /// Zero-based destination page index.
    pub target_page: usize,
}

/// One page passed to [`build_multipage_pdf`].
#[derive(Debug, Clone)]
pub(crate) struct PdfPageSpec {
    pub width_mm: f64,
    pub height_mm: f64,
    /// Optional PDF Outline bookmark label (`"<id> <title>"`).
    pub bookmark: Option<String>,
    pub content: String,
    pub links: Vec<PdfLink>,
}

/// Subsetted font ready to be serialized as PDF objects.
pub(crate) struct EmbeddedFont {
    /// Content-stream resource key, e.g. `"F1"`.
    pub resource_name: String,
    /// Subset-tagged PostScript name, e.g. `"AAAAAA+DejaVuSans"`.
    pub base_font: String,
    pub is_cff: bool,
    pub font_bytes: Vec<u8>,
    pub ascent: i32,
    pub descent: i32,
    pub cap_height: i32,
    pub italic_angle: f64,
    pub bbox: [i32; 4],
    /// Glyph advance widths in 1000-unit glyph space indexed by remapped GID `0..len`.
    pub widths: Vec<f64>,
    /// Remapped GID -> logical Unicode string for `/ToUnicode`.
    pub to_unicode: BTreeMap<u16, String>,
}

struct LoadedFont<'a> {
    data: &'a [u8],
    face: rustybuzz::Face<'a>,
    postscript_name: String,
    is_cff: bool,
    units_per_em: f64,
    resource_name: Option<String>,
    remapper: GlyphRemapper,
    /// Remapped GID -> nominal width in 1000-unit glyph space.
    widths: BTreeMap<u16, f64>,
    /// Remapped GID -> logical Unicode text.
    to_unicode: BTreeMap<u16, String>,
}

impl<'a> LoadedFont<'a> {
    fn from_bytes(data: &'a [u8], fallback_idx: usize) -> Option<Self> {
        let ttf = TtfFace::parse(data, 0).ok()?;
        let upem = ttf.units_per_em() as f64;
        if !(upem > 0.0) {
            return None;
        }
        let raw = ttf.raw_face();
        let is_glyf = raw.table(Tag::from_bytes(b"glyf")).is_some();
        let is_cff = !is_glyf && raw.table(Tag::from_bytes(b"CFF ")).is_some();
        if !is_glyf && !is_cff {
            return None;
        }
        let ps_name = extract_postscript_name(&ttf, fallback_idx);
        let rb = rustybuzz::Face::from_slice(data, 0)?;
        Some(Self {
            data,
            face: rb,
            postscript_name: ps_name,
            is_cff,
            units_per_em: upem,
            resource_name: None,
            remapper: GlyphRemapper::new(),
            widths: BTreeMap::new(),
            to_unicode: BTreeMap::new(),
        })
    }

    fn has_char(&self, ch: char) -> bool {
        self.face.glyph_index(ch).is_some_and(|g| g.0 != 0)
    }

    fn ensure_resource(&mut self, next_num: &mut usize) -> String {
        if let Some(name) = &self.resource_name {
            return name.clone();
        }
        // Guarantee .notdef sits at GID 0.
        let notdef_new = self.remapper.remap(0);
        let notdef_w = self
            .face
            .glyph_hor_advance(GlyphId(0))
            .map(|a| a as f64 * 1000.0 / self.units_per_em)
            .unwrap_or(500.0);
        self.widths.entry(notdef_new).or_insert(notdef_w);
        let name = format!("F{}", *next_num);
        *next_num += 1;
        self.resource_name = Some(name.clone());
        name
    }

    fn remap_glyph(&mut self, old_gid: u16) -> u16 {
        let new_gid = self.remapper.remap(old_gid);
        if let std::collections::btree_map::Entry::Vacant(e) = self.widths.entry(new_gid) {
            let adv = self
                .face
                .glyph_hor_advance(GlyphId(old_gid))
                .map(|a| a as f64 * 1000.0 / self.units_per_em)
                .unwrap_or(0.0);
            e.insert(adv);
        }
        new_gid
    }
}

struct ShapedGlyph {
    new_gid: u16,
    nominal_w_1000: f64,
    x_advance_1000: f64,
    x_offset_1000: f64,
    y_offset_1000: f64,
}

struct ShapedFontRun {
    resource_name: String,
    is_rtl: bool,
    logical_text: String,
    glyphs: Vec<ShapedGlyph>,
    total_advance_1000: f64,
}

/// Manages the built-in compact font plus any caller-injected external font buffers,
/// performs BiDi reordering and `rustybuzz` shaping, tracks used glyphs, and produces
/// subsetted [`EmbeddedFont`] payloads for PDF embedding.
pub(crate) struct PdfFontContext<'a> {
    fonts: Vec<LoadedFont<'a>>,
    next_resource_num: usize,
}

impl<'a> PdfFontContext<'a> {
    pub(crate) fn new(extra_fonts: &[&'a [u8]]) -> Self {
        let mut fonts = Vec::with_capacity(1 + extra_fonts.len());
        if let Some(builtin) = LoadedFont::from_bytes(BUILTIN_FONT, 0) {
            fonts.push(builtin);
        }
        for (i, bytes) in extra_fonts.iter().enumerate() {
            if let Some(f) = LoadedFont::from_bytes(bytes, i + 1) {
                fonts.push(f);
            }
        }
        Self { fonts, next_resource_num: 1 }
    }

    fn pick_font_for_char(&self, ch: char, preferred: Option<usize>) -> usize {
        if let Some(pref) = preferred {
            if self.fonts.get(pref).is_some_and(|f| f.has_char(ch)) {
                return pref;
            }
        }
        for (idx, f) in self.fonts.iter().enumerate() {
            if f.has_char(ch) {
                return idx;
            }
        }
        0
    }

    fn split_into_font_runs<'b>(&self, run_str: &'b str, is_rtl: bool) -> Vec<(usize, &'b str)> {
        if run_str.is_empty() || self.fonts.is_empty() {
            return Vec::new();
        }
        // For RTL runs (e.g. Arabic), pick the fallback font of the first non-ASCII strong character
        // so embedded spaces/punctuation inside an RTL phrase stay in the same shaping run.
        let rtl_pref = if is_rtl {
            run_str
                .chars()
                .find(|c| !c.is_whitespace() && !c.is_ascii())
                .map(|c| self.pick_font_for_char(c, None))
        } else {
            None
        };

        let mut out: Vec<(usize, &'b str)> = Vec::new();
        let mut cur_font: Option<usize> = None;
        let mut cur_start = 0usize;
        for (byte_idx, ch) in run_str.char_indices() {
            let pref = if is_rtl {
                rtl_pref
            } else if ch.is_whitespace() || is_combining_mark(ch) {
                cur_font
            } else {
                None
            };
            let fidx = self.pick_font_for_char(ch, pref);
            match cur_font {
                None => {
                    cur_font = Some(fidx);
                    cur_start = byte_idx;
                }
                Some(prev) if prev != fidx => {
                    out.push((prev, &run_str[cur_start..byte_idx]));
                    cur_font = Some(fidx);
                    cur_start = byte_idx;
                }
                Some(_) => {}
            }
        }
        if let Some(prev) = cur_font {
            out.push((prev, &run_str[cur_start..]));
        }
        // Within an RTL BiDi run, emit font runs right-to-left -> left-to-right so visual order holds
        // even when a single RTL phrase falls back across two fonts.
        if is_rtl && out.len() > 1 {
            out.reverse();
        }
        out
    }

    fn shape_text(&mut self, text: &str, record_usage: bool) -> (Vec<ShapedFontRun>, f64) {
        if text.is_empty() || self.fonts.is_empty() {
            return (Vec::new(), 0.0);
        }
        let bidi = BidiInfo::new(text, None);
        let mut runs = Vec::new();
        let mut total_w = 0.0;

        for para in &bidi.paragraphs {
            let para_range = para.range.clone();
            if para_range.is_empty() {
                continue;
            }
            let (levels, visual_runs) = bidi.visual_runs(para, para_range);
            for vr in visual_runs {
                let is_rtl = levels[vr.start].is_rtl();
                let slice = &text[vr];
                let font_runs = self.split_into_font_runs(slice, is_rtl);
                for (font_idx, seg) in font_runs {
                    if seg.is_empty() {
                        continue;
                    }
                    let shaped = self.shape_font_run(font_idx, seg, is_rtl, record_usage);
                    total_w += shaped.total_advance_1000;
                    runs.push(shaped);
                }
            }
        }
        (runs, total_w)
    }

    fn shape_font_run(&mut self, font_idx: usize, seg: &str, is_rtl: bool, record_usage: bool) -> ShapedFontRun {
        let mut buf = UnicodeBuffer::new();
        buf.push_str(seg);
        buf.set_direction(if is_rtl { Direction::RightToLeft } else { Direction::LeftToRight });
        buf.guess_segment_properties();

        let (glyph_infos, glyph_pos, upem) = {
            let font = &self.fonts[font_idx];
            let shaped = rustybuzz::shape(&font.face, &[], buf);
            let infos = shaped.glyph_infos().to_vec();
            let pos = shaped.glyph_positions().to_vec();
            (infos, pos, font.units_per_em)
        };

        // Compute logical byte spans for each cluster offset present in `glyph_infos`.
        let mut cluster_starts: Vec<usize> = glyph_infos.iter().map(|g| g.cluster as usize).collect();
        cluster_starts.sort_unstable();
        cluster_starts.dedup();
        let cluster_span = |c: usize| -> &str {
            let start = c.min(seg.len());
            let end = cluster_starts
                .iter()
                .copied()
                .find(|&x| x > c)
                .unwrap_or(seg.len())
                .min(seg.len());
            if start < end && seg.is_char_boundary(start) && seg.is_char_boundary(end) {
                &seg[start..end]
            } else {
                ""
            }
        };

        let resource_name = if record_usage {
            self.fonts[font_idx].ensure_resource(&mut self.next_resource_num)
        } else {
            String::new()
        };

        let scale = 1000.0 / upem;
        let mut glyphs = Vec::with_capacity(glyph_infos.len());
        let mut total_advance_1000 = 0.0;

        let font = &mut self.fonts[font_idx];
        let mut i = 0;
        while i < glyph_infos.len() {
            let cluster = glyph_infos[i].cluster as usize;
            let mut j = i + 1;
            while j < glyph_infos.len() && glyph_infos[j].cluster as usize == cluster {
                j += 1;
            }
            let ctext = cluster_span(cluster);
            let cchars: Vec<char> = ctext.chars().collect();
            let group_len = j - i;

            for k in 0..group_len {
                let info = &glyph_infos[i + k];
                let pos = &glyph_pos[i + k];
                let old_gid = info.glyph_id as u16;
                let x_advance_1000 = pos.x_advance as f64 * scale;
                let x_offset_1000 = pos.x_offset as f64 * scale;
                let y_offset_1000 = pos.y_offset as f64 * scale;
                total_advance_1000 += x_advance_1000;

                if record_usage {
                    let new_gid = font.remap_glyph(old_gid);
                    let nominal_w_1000 = font.widths.get(&new_gid).copied().unwrap_or(x_advance_1000);
                    if new_gid != 0 && !ctext.is_empty() {
                        if group_len == 1 {
                            font.to_unicode.entry(new_gid).or_insert_with(|| ctext.to_string());
                        } else if !is_rtl && cchars.len() == group_len {
                            font.to_unicode.entry(new_gid).or_insert_with(|| cchars[k].to_string());
                        } else if k == 0 {
                            font.to_unicode.entry(new_gid).or_insert_with(|| ctext.to_string());
                        }
                    }
                    glyphs.push(ShapedGlyph {
                        new_gid,
                        nominal_w_1000,
                        x_advance_1000,
                        x_offset_1000,
                        y_offset_1000,
                    });
                }
            }
            i = j;
        }

        ShapedFontRun {
            resource_name,
            is_rtl,
            logical_text: seg.to_string(),
            glyphs,
            total_advance_1000,
        }
    }

    /// Emits shaped PDF text (with optional white halo rectangle) at `at` in PDF points.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_text(
        &mut self,
        c: &mut String,
        at: P2,
        text: &str,
        size_pt: f64,
        anchor: TextAnchor,
        rotation: f64,
        halo: bool,
    ) {
        if text.is_empty() || !(size_pt > 0.0) {
            return;
        }
        let (runs, total_1000) = self.shape_text(text, true);
        if runs.is_empty() {
            return;
        }
        let w = total_1000 * size_pt / 1000.0;
        let dx = match anchor {
            TextAnchor::Left => 0.0,
            TextAnchor::Center => -w * 0.5,
            TextAnchor::Right => -w,
        };
        let dy = if halo { -size_pt * 0.35 } else { 0.0 };
        let (sa, ca) = if rotation.abs() > 1e-6 { rotation.sin_cos() } else { (0.0, 1.0) };

        if halo {
            let pad_x = size_pt * 0.14;
            let pad_y = size_pt * 0.10;
            let rw = w + 2.0 * pad_x;
            let rh = size_pt * 1.05 + 2.0 * pad_y;
            let rx = dx - pad_x;
            let ry = -size_pt * 0.525 - pad_y;
            if rotation.abs() > 1e-6 {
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
            } else {
                let _ = writeln!(
                    c,
                    "q 1 g {} {} {} {} re f Q",
                    num(at[0] + rx),
                    num(at[1] + ry),
                    num(rw),
                    num(rh)
                );
            }
        }

        let mut cursor_x = dx;
        for run in &runs {
            if run.glyphs.is_empty() {
                continue;
            }
            if run.is_rtl {
                // Wrap RTL runs in ActualText so copy/paste and PDF text extractors recover exact
                // logical reading order while glyphs remain visually shaped right-to-left.
                let _ = writeln!(c, "/Span << /ActualText <{}> >> BDC", utf16be_hex(&run.logical_text));
            }
            let x0 = at[0] + cursor_x * ca - dy * sa;
            let y0 = at[1] + cursor_x * sa + dy * ca;
            write_shaped_run_bt(c, &run.resource_name, size_pt, ca, sa, x0, y0, &run.glyphs);
            if run.is_rtl {
                c.push_str("EMC\n");
            }
            cursor_x += run.total_advance_1000 * size_pt / 1000.0;
        }
    }

    /// Subsets every used font down to only the shaped glyphs referenced in the PDF content.
    pub(crate) fn finish_fonts(self) -> Vec<EmbeddedFont> {
        let mut out = Vec::new();
        for (idx, font) in self.fonts.into_iter().enumerate() {
            let Some(resource_name) = font.resource_name else {
                continue;
            };
            let subset_bytes = subsetter::subset(font.data, 0, &font.remapper)
                .unwrap_or_else(|_| font.data.to_vec());
            let (embed_bytes, is_cff) = if font.is_cff {
                match extract_cff_table(&subset_bytes) {
                    Some(cff) => (cff, true),
                    None => (subset_bytes, false),
                }
            } else {
                (subset_bytes, false)
            };

            let tag = subset_tag(idx);
            let base_font = format!("{tag}+{}", font.postscript_name);
            let ttf = TtfFace::parse(font.data, 0).expect("validated font stays valid");
            let scale = 1000.0 / font.units_per_em;
            let ascent = (ttf.ascender() as f64 * scale).round() as i32;
            let descent = (ttf.descender() as f64 * scale).round() as i32;
            let cap_height = ttf
                .capital_height()
                .map(|v| (v as f64 * scale).round() as i32)
                .unwrap_or((ascent as f64 * 0.72).round() as i32);
            let italic_angle = ttf.italic_angle() as f64;
            let gbb = ttf.global_bounding_box();
            let bbox = [
                (gbb.x_min as f64 * scale).round() as i32,
                (gbb.y_min as f64 * scale).round() as i32,
                (gbb.x_max as f64 * scale).round() as i32,
                (gbb.y_max as f64 * scale).round() as i32,
            ];

            let max_gid = font.widths.keys().next_back().copied().unwrap_or(0) as usize;
            let mut widths = vec![500.0; max_gid + 1];
            for (gid, w) in font.widths {
                widths[gid as usize] = (w * 100.0).round() / 100.0;
            }

            out.push(EmbeddedFont {
                resource_name,
                base_font,
                is_cff,
                font_bytes: embed_bytes,
                ascent,
                descent,
                cap_height,
                italic_angle,
                bbox,
                widths,
                to_unicode: font.to_unicode,
            });
        }
        out
    }
}

fn write_shaped_run_bt(
    c: &mut String,
    res_name: &str,
    size_pt: f64,
    ca: f64,
    sa: f64,
    x0: f64,
    y0: f64,
    glyphs: &[ShapedGlyph],
) {
    let has_xy_offset = glyphs
        .iter()
        .any(|g| g.x_offset_1000.abs() > 0.25 || g.y_offset_1000.abs() > 0.25);
    if has_xy_offset {
        let _ = write!(c, "BT /{res_name} {} Tf ", num(size_pt));
        let mut pen_1000 = 0.0;
        for g in glyphs {
            let gx = x0 + ((pen_1000 + g.x_offset_1000) * ca - g.y_offset_1000 * sa) * size_pt / 1000.0;
            let gy = y0 + ((pen_1000 + g.x_offset_1000) * sa + g.y_offset_1000 * ca) * size_pt / 1000.0;
            let _ = write!(
                c,
                "{} {} {} {} {} {} Tm <{:04X}> Tj ",
                num(ca),
                num(sa),
                num(-sa),
                num(ca),
                num(gx),
                num(gy),
                g.new_gid
            );
            pen_1000 += g.x_advance_1000;
        }
        c.push_str("ET\n");
        return;
    }

    let has_kern = glyphs
        .iter()
        .any(|g| (g.x_advance_1000 - g.nominal_w_1000).abs() > 0.5);
    let _ = write!(c, "BT /{res_name} {} Tf ", num(size_pt));
    if sa.abs() > 1e-6 || (ca - 1.0).abs() > 1e-6 {
        let _ = write!(
            c,
            "{} {} {} {} {} {} Tm ",
            num(ca),
            num(sa),
            num(-sa),
            num(ca),
            num(x0),
            num(y0)
        );
    } else {
        let _ = write!(c, "{} {} Td ", num(x0), num(y0));
    }

    if !has_kern {
        c.push('<');
        for g in glyphs {
            let _ = write!(c, "{:04X}", g.new_gid);
        }
        c.push_str("> Tj ET\n");
    } else {
        c.push('[');
        for g in glyphs {
            let _ = write!(c, "<{:04X}>", g.new_gid);
            let adj = g.nominal_w_1000 - g.x_advance_1000;
            if adj.abs() > 0.5 {
                let _ = write!(c, " {} ", num(adj));
            }
        }
        c.push_str("] TJ ET\n");
    }
}

fn is_combining_mark(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x0591..=0x05BD
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06ED
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F
    )
}

fn extract_cff_table(sfnt_bytes: &[u8]) -> Option<Vec<u8>> {
    let face = TtfFace::parse(sfnt_bytes, 0).ok()?;
    face.raw_face().table(Tag::from_bytes(b"CFF ")).map(|b| b.to_vec())
}

fn extract_postscript_name(face: &TtfFace<'_>, idx: usize) -> String {
    for name in face.names() {
        if name.name_id == name_id::POST_SCRIPT_NAME {
            if let Some(s) = name.to_string() {
                let clean = sanitize_pdf_name(&s);
                if !clean.is_empty() {
                    return clean;
                }
            }
        }
    }
    format!("OpenBIMFont{idx}")
}

fn sanitize_pdf_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect()
}

fn subset_tag(idx: usize) -> String {
    let mut n = idx;
    let mut chars = [b'A'; 6];
    for i in (0..6).rev() {
        chars[i] = b'A' + (n % 26) as u8;
        n /= 26;
    }
    String::from_utf8(chars.to_vec()).unwrap_or_else(|_| "AAAAAA".into())
}

/// Encodes a Rust UTF-8 string as a PDF UTF-16BE hex string with BOM (`FEFF...`, no angle brackets).
fn utf16be_hex(s: &str) -> String {
    let mut out = String::with_capacity(4 + s.len() * 4);
    out.push_str("FEFF");
    for u in s.encode_utf16() {
        let _ = write!(out, "{u:04X}");
    }
    out
}

/// Encodes raw UTF-16BE hex (no BOM) for `/ToUnicode` CMap target values.
fn utf16be_raw_hex(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 4);
    for u in s.encode_utf16() {
        let _ = write!(out, "{u:04X}");
    }
    out
}

/// Builds a PDF `/ToUnicode` CMap mapping remapped 16-bit GIDs to exact Unicode strings.
fn build_to_unicode_cmap(map: &BTreeMap<u16, String>) -> String {
    let mut s = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /OpenBIM-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );
    let entries: Vec<(&u16, &String)> = map.iter().collect();
    for chunk in entries.chunks(100) {
        let _ = writeln!(s, "{} beginbfchar", chunk.len());
        for (gid, text) in chunk {
            let _ = writeln!(s, "<{:04X}> <{}>", gid, utf16be_raw_hex(text));
        }
        s.push_str("endbfchar\n");
    }
    s.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    s
}

/// Returns PDF stroke/fill color operators for a drawing layer matching `spec/cli.md` and SVG.
pub(crate) fn layer_color_setup(layer: Layer) -> &'static str {
    match layer {
        Layer::Hatch => "0.38 G 0 g",
        Layer::Grid => "0.5412 0.5804 0.6275 RG 0.5412 0.5804 0.6275 rg",
        _ => "0 G 0 g",
    }
}

/// The drawing as a single-page PDF 1.7 document using the compact built-in technical TTF.
pub fn to_pdf(drawing: &Drawing) -> Vec<u8> {
    to_pdf_with_fonts(drawing, &[])
}

/// The drawing as a single-page PDF 1.7 document with optional external font fallback buffers.
pub fn to_pdf_with_fonts(drawing: &Drawing, extra_fonts: &[&[u8]]) -> Vec<u8> {
    let frame = Frame::of(drawing);
    let mut fonts = PdfFontContext::new(extra_fonts);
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
    let crop_rect = drawing.crop.map(|[cx, cy, cw, ch]| {
        let p0 = frame.up([cx, cy]);
        let p1 = frame.up([cx + cw, cy + ch]);
        (
            p0[0].min(p1[0]) * PT,
            p0[1].min(p1[1]) * PT,
            (p1[0] - p0[0]).abs() * PT,
            (p1[1] - p0[1]).abs() * PT,
        )
    });
    if let Some((rx, ry, rw, rh)) = crop_rect {
        let _ = writeln!(c, "q {} {} {} {} re W n", num(rx), num(ry), num(rw), num(rh));
    }

    for layer in Layer::ALL {
        let items: Vec<_> = drawing.items.iter().enumerate().filter(|(_, it)| it.layer == layer).collect();
        let has_legacy_sym = layer == Layer::Symbol && !drawing.symbols.is_empty();
        if items.is_empty() && !has_legacy_sym {
            continue;
        }
        let _ = writeln!(c, "/OC /{} BDC", layer.name());
        let color_setup = layer_color_setup(layer);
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
                    let white_fill = is_white_fill(fill.as_deref());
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
                    fonts.write_text(&mut c, pt_xy(*at), text, *height_mm * PT, *anchor, *rotation, true);
                }
                Shape::Dimension { a, b, text } => {
                    let marks = dim_marks(frame.down(*a), frame.down(*b));
                    let ov = drawing.dim_label_overrides.get(&idx).map(|&(p, r)| (pt_xy(p), r));
                    write_pdf_dim(&mut c, &mut fonts, &marks, text, frame.height, &pt_down, ov);
                }
                Shape::OffsetDimension { a, b, offset, text } => {
                    let (a_off, b_off) = offset_dim_points(*a, *b, *offset);
                    let marks = offset_dim_marks(frame.down(*a), frame.down(*b), frame.down(a_off), frame.down(b_off));
                    let ov = drawing.dim_label_overrides.get(&idx).map(|&(p, r)| (pt_xy(p), r));
                    write_pdf_dim(&mut c, &mut fonts, &marks, text, frame.height, &pt_down, ov);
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
                                if is_white_fill(fill.as_deref()) {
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
                                fonts.write_text(&mut c, pt_xy(*at), text, *height_mm * PT, *anchor, *rotation, true);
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

    if let Some((rx, ry, rw, rh)) = crop_rect {
        c.push_str("Q\n");
        let _ = writeln!(
            c,
            "/OC /ANNOTATION BDC\nq 0.5412 0.5804 0.6275 RG 0.5102 w [2.8346 1.7008] 0 d {} {} {} {} re S Q\nEMC",
            num(rx),
            num(ry),
            num(rw),
            num(rh)
        );
    }

    let page = PdfPageSpec {
        width_mm: frame.width,
        height_mm: frame.height,
        bookmark: None,
        content: c,
        links: Vec::new(),
    };
    build_multipage_pdf(&[page], fonts.finish_fonts())
}

pub(crate) fn is_white_fill(fill: Option<&str>) -> bool {
    fill.is_some_and(|col| matches!(col.trim().to_ascii_lowercase().as_str(), "#fff" | "#ffffff" | "white"))
}

fn write_pdf_dim(
    c: &mut String,
    fonts: &mut PdfFontContext<'_>,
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
    fonts.write_text(c, at_pt, text, size, TextAnchor::Center, rot, true);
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

pub(crate) fn write_pdf_circle_filled(c: &mut String, center: P2, r: f64, reset_dash: bool, gray: f64) {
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

/// Writes a unified 1-to-N page PDF 1.7 document with layer OCGs, subsetted CID fonts,
/// outline bookmarks per page, and internal clickable `/Link` annotations.
pub(crate) fn build_multipage_pdf(pages: &[PdfPageSpec], fonts: Vec<EmbeddedFont>) -> Vec<u8> {
    let mut objs: Vec<Vec<u8>> = Vec::new();
    let reserve = |objs: &mut Vec<Vec<u8>>| -> usize {
        objs.push(Vec::new());
        objs.len() // 1-based PDF object number
    };

    let catalog_id = reserve(&mut objs);
    let pages_id = reserve(&mut objs);

    // Layer OCGs (all 8 layers).
    let ocg_ids: Vec<usize> = Layer::ALL
        .iter()
        .map(|l| {
            let id = reserve(&mut objs);
            objs[id - 1] = format!("<< /Type /OCG /Name ({}) >>", l.name()).into_bytes();
            id
        })
        .collect();
    let ocg_refs = ocg_ids.iter().map(|id| format!("{id} 0 R")).collect::<Vec<_>>().join(" ");
    let props_dict = Layer::ALL
        .iter()
        .zip(&ocg_ids)
        .map(|(l, id)| format!("/{} {id} 0 R", l.name()))
        .collect::<Vec<_>>()
        .join(" ");

    // Embedded subsetted CID fonts.
    let mut font_res_entries = Vec::with_capacity(fonts.len());
    for f in &fonts {
        let font_file_id = reserve(&mut objs);
        let desc_id = reserve(&mut objs);
        let cid_id = reserve(&mut objs);
        let cmap_id = reserve(&mut objs);
        let type0_id = reserve(&mut objs);

        let mut ff_obj = if f.is_cff {
            format!("<< /Length {} /Subtype /CIDFontType0C >>\nstream\n", f.font_bytes.len()).into_bytes()
        } else {
            format!("<< /Length {} /Length1 {} >>\nstream\n", f.font_bytes.len(), f.font_bytes.len()).into_bytes()
        };
        ff_obj.extend_from_slice(&f.font_bytes);
        ff_obj.extend_from_slice(b"\nendstream");
        objs[font_file_id - 1] = ff_obj;

        let ff_key = if f.is_cff { "/FontFile3" } else { "/FontFile2" };
        objs[desc_id - 1] = format!(
            "<< /Type /FontDescriptor /FontName /{} /Flags 4 /FontBBox [{} {} {} {}] /ItalicAngle {} /Ascent {} /Descent {} /CapHeight {} /StemV 80 {ff_key} {font_file_id} 0 R >>",
            f.base_font, f.bbox[0], f.bbox[1], f.bbox[2], f.bbox[3], num(f.italic_angle), f.ascent, f.descent, f.cap_height
        )
        .into_bytes();

        let w_vals = f.widths.iter().map(|w| num(*w)).collect::<Vec<_>>().join(" ");
        let (cid_subtype, cid_to_gid) = if f.is_cff {
            ("CIDFontType0", "")
        } else {
            ("CIDFontType2", " /CIDToGIDMap /Identity")
        };
        objs[cid_id - 1] = format!(
            "<< /Type /Font /Subtype /{cid_subtype} /BaseFont /{} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {desc_id} 0 R /W [0 [{w_vals}]]{cid_to_gid} >>",
            f.base_font
        )
        .into_bytes();

        let cmap = build_to_unicode_cmap(&f.to_unicode);
        let mut cmap_obj = format!("<< /Length {} >>\nstream\n", cmap.len()).into_bytes();
        cmap_obj.extend_from_slice(cmap.as_bytes());
        cmap_obj.extend_from_slice(b"endstream");
        objs[cmap_id - 1] = cmap_obj;

        objs[type0_id - 1] = format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{} /Encoding /Identity-H /DescendantFonts [{cid_id} 0 R] /ToUnicode {cmap_id} 0 R >>",
            f.base_font
        )
        .into_bytes();
        font_res_entries.push(format!("/{} {type0_id} 0 R", f.resource_name));
    }
    let font_res_str = if font_res_entries.is_empty() {
        String::new()
    } else {
        format!(" /Font << {} >>", font_res_entries.join(" "))
    };

    // Reserve page object ids first so /Link /Dest and /Outlines can reference any target page.
    let page_ids: Vec<usize> = (0..pages.len()).map(|_| reserve(&mut objs)).collect();
    let content_ids: Vec<usize> = pages
        .iter()
        .map(|p| {
            let id = reserve(&mut objs);
            let mut stream = format!("<< /Length {} >>\nstream\n", p.content.len()).into_bytes();
            stream.extend_from_slice(p.content.as_bytes());
            stream.extend_from_slice(b"endstream");
            objs[id - 1] = stream;
            id
        })
        .collect();

    for (pi, page) in pages.iter().enumerate() {
        let mut annot_ids = Vec::new();
        for link in &page.links {
            if let Some(&target_id) = page_ids.get(link.target_page) {
                let aid = reserve(&mut objs);
                objs[aid - 1] = format!(
                    "<< /Type /Annot /Subtype /Link /Rect [{} {} {} {}] /Border [0 0 0] /Dest [{target_id} 0 R /Fit] >>",
                    num(link.rect[0]),
                    num(link.rect[1]),
                    num(link.rect[2]),
                    num(link.rect[3])
                )
                .into_bytes();
                annot_ids.push(aid);
            }
        }
        let annots_entry = if annot_ids.is_empty() {
            String::new()
        } else {
            let refs = annot_ids.iter().map(|id| format!("{id} 0 R")).collect::<Vec<_>>().join(" ");
            format!(" /Annots [{refs}]")
        };
        objs[page_ids[pi] - 1] = format!(
            "<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 {} {}] /Resources <<{font_res_str} /Properties << {props_dict} >> >>{annots_entry} /Contents {} 0 R >>",
            num(page.width_mm * PT),
            num(page.height_mm * PT),
            content_ids[pi]
        )
        .into_bytes();
    }

    let kids = page_ids.iter().map(|id| format!("{id} 0 R")).collect::<Vec<_>>().join(" ");
    objs[pages_id - 1] = format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", page_ids.len()).into_bytes();

    // PDF Outline bookmarks (one per sheet with a bookmark title).
    let bookmark_pages: Vec<(usize, &str)> = pages
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.bookmark.as_deref().map(|t| (i, t)))
        .collect();
    let outlines_entry = if bookmark_pages.is_empty() {
        String::new()
    } else {
        let outlines_id = reserve(&mut objs);
        let item_ids: Vec<usize> = (0..bookmark_pages.len()).map(|_| reserve(&mut objs)).collect();
        for (k, &(pi, title)) in bookmark_pages.iter().enumerate() {
            let mut extra = String::new();
            if k > 0 {
                let _ = write!(extra, " /Prev {} 0 R", item_ids[k - 1]);
            }
            if k + 1 < item_ids.len() {
                let _ = write!(extra, " /Next {} 0 R", item_ids[k + 1]);
            }
            objs[item_ids[k] - 1] = format!(
                "<< /Title <{}> /Parent {outlines_id} 0 R /Dest [{} 0 R /Fit]{extra} >>",
                utf16be_hex(title),
                page_ids[pi]
            )
            .into_bytes();
        }
        objs[outlines_id - 1] = format!(
            "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {} >>",
            item_ids[0],
            item_ids[item_ids.len() - 1],
            item_ids.len()
        )
        .into_bytes();
        format!(" /Outlines {outlines_id} 0 R /PageMode /UseOutlines")
    };

    objs[catalog_id - 1] = format!(
        "<< /Type /Catalog /Pages {pages_id} 0 R /OCProperties << /OCGs [{ocg_refs}] /D << /Name (Layers) /Order [{ocg_refs}] /ON [{ocg_refs}] >> >>{outlines_entry} >>"
    )
    .into_bytes();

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
    let _ = write!(tail, "trailer\n<< /Size {} /Root {catalog_id} 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1);
    out.extend_from_slice(tail.as_bytes());
    out
}

/// Decodes `<HEX>` glyph strings emitted in a PDF's content streams using its embedded
/// `/ToUnicode` `beginbfchar` maps (used by unit tests across `bim-draw`).
#[cfg(test)]
pub(crate) fn extract_pdf_unicode_text(pdf: &[u8]) -> String {
    let text = String::from_utf8_lossy(pdf);
    let mut maps: BTreeMap<u16, String> = BTreeMap::new();
    let mut pos = 0;
    while let Some(rel) = text[pos..].find("beginbfchar") {
        let start = pos + rel + "beginbfchar".len();
        let Some(end_rel) = text[start..].find("endbfchar") else { break };
        for line in text[start..start + end_rel].lines() {
            let line = line.trim();
            if !line.starts_with('<') {
                continue;
            }
            let parts: Vec<&str> = line.split('>').collect();
            if parts.len() >= 2 {
                let gid_hex = parts[0].trim_start_matches('<').trim();
                let u_hex = parts[1].trim().trim_start_matches('<').trim();
                if let Ok(gid) = u16::from_str_radix(gid_hex, 16) {
                    let units: Vec<u16> = (0..u_hex.len())
                        .step_by(4)
                        .filter_map(|i| u16::from_str_radix(u_hex.get(i..i + 4)?, 16).ok())
                        .collect();
                    if let Ok(s) = String::from_utf16(&units) {
                        maps.insert(gid, s);
                    }
                }
            }
        }
        pos = start + end_rel;
    }

    // Extract text from <HEX> Tj and [...] TJ plus /ActualText <FEFF...> spans.
    let mut out = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(at) = trimmed.find("/ActualText <") {
            let rest = &trimmed[at + "/ActualText <".len()..];
            if let Some(end) = rest.find('>') {
                let hex = rest[..end].strip_prefix("FEFF").unwrap_or(&rest[..end]);
                let units: Vec<u16> = (0..hex.len())
                    .step_by(4)
                    .filter_map(|i| u16::from_str_radix(hex.get(i..i + 4)?, 16).ok())
                    .collect();
                if let Ok(s) = String::from_utf16(&units) {
                    out.push_str(&s);
                    out.push('\n');
                }
            }
        } else if trimmed.starts_with("BT ") && (trimmed.contains("> Tj") || trimmed.contains("] TJ")) {
            let mut cursor = 0;
            while let Some(lt) = trimmed[cursor..].find('<') {
                let s0 = cursor + lt + 1;
                let Some(gt) = trimmed[s0..].find('>') else { break };
                let hex = &trimmed[s0..s0 + gt];
                for i in (0..hex.len()).step_by(4) {
                    if let Some(sub) = hex.get(i..i + 4) {
                        if let Ok(gid) = u16::from_str_radix(sub, 16) {
                            if let Some(ch) = maps.get(&gid) {
                                out.push_str(ch);
                            }
                        }
                    }
                }
                cursor = s0 + gt + 1;
            }
            out.push('\n');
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
        let sx: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        let tail = std::str::from_utf8(&pdf[sx..]).unwrap();
        let header = tail.lines().nth(1).unwrap();
        let n_entries: usize = header.split_whitespace().nth(1).unwrap().parse().unwrap();
        let n_objs = n_entries - 1;
        let entries: Vec<&str> = tail.lines().skip(3).take(n_objs).collect();
        assert_eq!(entries.len(), n_objs);
        for (i, e) in entries.iter().enumerate() {
            assert_eq!(e.len(), 19, "{e:?}");
            let off: usize = e[..10].parse().unwrap();
            assert!(pdf[off..].starts_with(format!("{} 0 obj\n", i + 1).as_bytes()), "object {}", i + 1);
        }
    }

    #[test]
    fn strokes_sit_in_their_layer_with_cid_unicode_font() {
        let pdf_bytes = to_pdf(&sample());
        let pdf = String::from_utf8_lossy(&pdf_bytes).into_owned();
        assert!(pdf.contains("/OC /CUT BDC\nq 0 G 0 g 1 J 1 j 1.4173 w\n28.3465 28.3465 m\n"));
        assert!(pdf.contains("/OC /HIDDEN BDC\nq 0 G 0 g 1 J 1 j 0.5102 w\n[6.1228 1.5307] 0 d\n"));
        assert!(pdf.contains("/Subtype /CIDFontType2"));
        assert!(pdf.contains("/ToUnicode "));
        assert!(pdf.contains("/Encoding /Identity-H"));
        for l in Layer::ALL {
            assert!(pdf.contains(&format!("/{0} ", l.name())) && pdf.contains(&format!("/Name ({}) ", l.name())));
        }
        assert_eq!(pdf.matches(" BDC").count(), pdf.matches("EMC").count());
        assert!(extract_pdf_unicode_text(&pdf_bytes).contains("4000"));
    }

    #[test]
    fn builtin_font_is_compact_and_shapes_unicode_and_crop_clip() {
        assert!(BUILTIN_FONT.len() < 400_000, "builtin font too big: {} bytes", BUILTIN_FONT.len());
        validate_font(BUILTIN_FONT).unwrap();
        let d = Drawing {
            view: "detail:plan:L1@1.2@0,0,2,2".into(),
            crop: Some([0.0, 0.0, 2.0, 2.0]),
            items: vec![Item {
                layer: Layer::Annotation,
                entity: "T1".into(),
                shape: Shape::Text {
                    at: [1.0, 1.0],
                    text: "Café ΩαβΔ План ±°∅²³½¼¾⅛".into(),
                    height_mm: 3.0,
                    anchor: TextAnchor::Center,
                    rotation: 0.0,
                },
            }],
            ..Drawing::default()
        };
        let pdf_bytes = to_pdf(&d);
        let pdf = String::from_utf8_lossy(&pdf_bytes);
        assert!(pdf.contains("re W n"), "detail crop must emit vector clip path");
        let extracted = extract_pdf_unicode_text(&pdf_bytes);
        assert!(extracted.contains("Café ΩαβΔ План ±°∅²³½¼¾⅛"), "got: {extracted:?}");
    }

    #[test]
    fn an_empty_drawing_is_one_blank_page() {
        let pdf = String::from_utf8_lossy(&to_pdf(&Drawing::default())).into_owned();
        assert!(pdf.contains("/MediaBox [0 0 56.6929 56.6929]") && pdf.contains("/Length 0 >>"));
        assert!(!pdf.contains("/Subtype /Type0"), "blank drawing should not embed unused fonts");
    }
}
