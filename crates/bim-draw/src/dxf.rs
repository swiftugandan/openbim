//! DXF output of a [`Drawing`] (spec/cli.md): AutoCAD 2013 ASCII (`AC1027`).
//!
//! Units are paper millimetres (`$INSUNITS` 4) at 1:100 in the frame of [`Frame::up`]: the SVG's
//! coordinates with y up. Coordinates are written to 0.0001 mm.
//!
//! * One layer per drawing layer of spec/cli.md (all six) with its lineweight (1/100 mm); HIDDEN
//!   uses the `DASHED` linetype (ISO 128 dashed line, dash 12·d and gap 3·d for d = 0.18 mm).
//!   Entities keep lineweight and linetype BYLAYER.
//! * CUT regions are closed LWPOLYLINEs, one per ring; for every cut entity one HATCH (user
//!   defined 45° lines, 1.5 mm apart, odd parity) whose boundary paths are exactly the rings of its
//!   cut region. The HATCH replaces the drawing's HATCH line items of that entity, which are its
//!   pattern (hatch lines of an entity without a cut region stay LINEs).
//! * Line sets are LINEs; a region on any other layer is closed LWPOLYLINEs.
//! * A dimension is the LINEs of its dimension line and ticks plus an MTEXT (bottom centre, 2.5 mm)
//!   holding the value as explicit text.
//! * Every entity carries XDATA of the application `OPENBIM` whose first string (code 1000) is the
//!   id of the entity shown. The id is written whole, even past the 255 bytes DXF allows an XDATA
//!   string, so that it stays exact (spec/cli.md).
//!
//! The file holds the structure AutoCAD expects of an R2013 drawing: HEADER, CLASSES, the nine
//! symbol tables, the model and paper space blocks, and the root dictionary with the layouts.
//! Handles are allocated sequentially and `$HANDSEED` is the next free one.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::paper::{dim_marks, num, offset_dim_marks, offset_dim_points, Frame, TEXT};
use crate::{Drawing, Layer, Shape, SymbolPrim, TextAnchor, P2, HATCH_SPACING, SCALE};

/// The application name of the XDATA carrying entity ids.
pub const APP: &str = "OPENBIM";
/// The linetype of HIDDEN.
pub const DASHED: &str = "DASHED";
/// The linetype of GRID.
pub const DASHDOT: &str = "DASHDOT";

/// Group-code/value writer with a sequential handle allocator and target space/block owner.
pub(crate) struct Out {
    pub(crate) s: String,
    pub(crate) next: u32,
    /// Active owner `BLOCK_RECORD` handle (`0` means default `*Model_Space` from `Fixed`).
    pub(crate) owner: u32,
    /// Whether newly emitted entities belong to Paper Space (`67 = 1`).
    pub(crate) in_paper: bool,
}

impl Out {
    pub(crate) fn new(next: u32) -> Out {
        Out { s: String::new(), next, owner: 0, in_paper: false }
    }
    pub(crate) fn handle(&mut self) -> u32 {
        let h = self.next;
        self.next += 1;
        h
    }
    /// One group: code and value, each on its own line.
    pub(crate) fn g(&mut self, code: u16, value: impl std::fmt::Display) {
        let _ = write!(self.s, "{code:>3}\n{value}\n");
    }
    pub(crate) fn h(&mut self, code: u16, handle: u32) {
        self.g(code, format_args!("{handle:X}"));
    }
    pub(crate) fn f(&mut self, code: u16, x: f64) {
        let t = num(x);
        // Floats keep a decimal point so readers never take them for integers.
        if t.contains('.') {
            self.g(code, t);
        } else {
            self.g(code, format_args!("{t}.0"));
        }
    }
    pub(crate) fn point(&mut self, code: u16, p: P2) {
        self.f(code, p[0]);
        self.f(code + 10, p[1]);
        self.f(code + 20, 0.0);
    }
    pub(crate) fn xy(&mut self, code: u16, p: P2) {
        self.f(code, p[0]);
        self.f(code + 10, p[1]);
    }
}

/// Paper Space layout descriptor for [`build_dxf_multi`].
#[derive(Debug, Clone)]
pub(crate) struct DxfLayoutSpec {
    pub(crate) name: String,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) paper_name: &'static str,
}

/// Allocated `BLOCK_RECORD` handle for a custom reusable `BLOCK` definition.
#[derive(Debug, Clone)]
pub(crate) struct DxfBlockHandle {
    pub(crate) name: String,
    pub(crate) br_handle: u32,
}

/// Sanitizes a DXF layout tab or block name (ASCII-safe, no AutoCAD-forbidden punctuation).
pub(crate) fn sanitize_dxf_name(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if matches!(ch, '<' | '>' | '/' | '\\' | '?' | '"' | ':' | ';' | '*' | '|' | '=' | ',' | '`') || ch.is_control() {
            out.push('_');
        } else if ch.is_whitespace() {
            if !out.ends_with('_') && !out.is_empty() {
                out.push('_');
            }
        } else if ch.is_ascii() {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 31 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("model") {
        fallback.to_string()
    } else {
        trimmed
    }
}

/// Handles of the fixed structure.
pub(crate) struct Fixed {
    t_vport: u32,
    t_ltype: u32,
    t_layer: u32,
    t_style: u32,
    t_view: u32,
    t_ucs: u32,
    t_appid: u32,
    t_dimstyle: u32,
    t_block_record: u32,
    pub(crate) br_model: u32,
    d_root: u32,
    d_group: u32,
    d_layout: u32,
    l_model: u32,
}

pub(crate) fn allocate_fixed(o: &mut Out) -> Fixed {
    Fixed {
        t_vport: o.handle(),
        t_ltype: o.handle(),
        t_layer: o.handle(),
        t_style: o.handle(),
        t_view: o.handle(),
        t_ucs: o.handle(),
        t_appid: o.handle(),
        t_dimstyle: o.handle(),
        t_block_record: o.handle(),
        br_model: o.handle(),
        d_root: o.handle(),
        d_group: o.handle(),
        d_layout: o.handle(),
        l_model: o.handle(),
    }
}

/// Writes a complete AC1027 document with custom reusable `BLOCK` definitions and one or more
/// Paper Space `LAYOUT` tabs (`*Paper_Space`, `*Paper_Space0`, ...).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_dxf_multi(
    model_width: f64,
    model_height: f64,
    layouts: &[DxfLayoutSpec],
    block_names: &[String],
    emit_block: impl Fn(&mut Out, &Fixed, usize, u32),
    emit_model: impl FnOnce(&mut Out, &Fixed, &[DxfBlockHandle]),
    emit_paper: impl Fn(&mut Out, &Fixed, usize, u32, &[DxfBlockHandle]),
) -> String {
    let default_layout;
    let layouts: &[DxfLayoutSpec] = if layouts.is_empty() {
        default_layout = [DxfLayoutSpec {
            name: "Layout1".into(),
            width: model_width,
            height: model_height,
            paper_name: "A3",
        }];
        &default_layout
    } else {
        layouts
    };

    let mut o = Out::new(1);
    let fx = allocate_fixed(&mut o);

    let mut paper_handles: Vec<(u32, u32, String)> = Vec::with_capacity(layouts.len());
    for i in 0..layouts.len() {
        let br_h = o.handle();
        let l_h = o.handle();
        let br_name = if i == 0 {
            "*Paper_Space".to_string()
        } else {
            format!("*Paper_Space{}", i - 1)
        };
        paper_handles.push((br_h, l_h, br_name));
    }
    let block_handles: Vec<DxfBlockHandle> = block_names
        .iter()
        .map(|name| DxfBlockHandle { name: name.clone(), br_handle: o.handle() })
        .collect();

    // Tables, blocks, entities, and objects go to `body` first so `$HANDSEED` is exact.
    let mut body = Out::new(o.next);
    tables(&mut body, &fx, model_width, model_height, &paper_handles, &block_handles);
    blocks(&mut body, &fx, &paper_handles, &block_handles, emit_block, &emit_paper);

    body.g(0, "SECTION");
    body.g(2, "ENTITIES");
    body.owner = fx.br_model;
    body.in_paper = false;
    emit_model(&mut body, &fx, &block_handles);
    if let Some(&(br0, _, _)) = paper_handles.first() {
        body.owner = br0;
        body.in_paper = true;
        emit_paper(&mut body, &fx, 0, br0, &block_handles);
    }
    body.owner = 0;
    body.in_paper = false;
    body.g(0, "ENDSEC");

    objects(&mut body, &fx, model_width, model_height, layouts, &paper_handles);
    body.g(0, "EOF");

    o.g(0, "SECTION");
    o.g(2, "HEADER");
    o.g(9, "$ACADVER");
    o.g(1, "AC1027");
    o.g(9, "$DWGCODEPAGE");
    o.g(3, "ANSI_1252");
    o.g(9, "$INSBASE");
    o.point(10, [0.0, 0.0]);
    o.g(9, "$EXTMIN");
    o.point(10, [0.0, 0.0]);
    o.g(9, "$EXTMAX");
    o.point(10, [model_width, model_height]);
    o.g(9, "$LIMMIN");
    o.xy(10, [0.0, 0.0]);
    o.g(9, "$LIMMAX");
    o.xy(10, [model_width, model_height]);
    o.g(9, "$LTSCALE");
    o.f(40, 1.0);
    o.g(9, "$CLAYER");
    o.g(8, "0");
    o.g(9, "$HANDSEED");
    o.h(5, body.next);
    o.g(9, "$MEASUREMENT");
    o.g(70, 1);
    o.g(9, "$LWDISPLAY");
    o.g(290, 1);
    o.g(9, "$INSUNITS");
    o.g(70, 4);
    o.g(0, "ENDSEC");
    o.g(0, "SECTION");
    o.g(2, "CLASSES");
    o.g(0, "ENDSEC");
    o.s.push_str(&body.s);
    o.s
}

/// Writes a complete AC1027 document using `emit_entities` to populate model space.
#[allow(dead_code)]
pub(crate) fn build_dxf(width: f64, height: f64, paper_name: &'static str, emit_entities: impl FnOnce(&mut Out, &Fixed)) -> String {
    let layouts = [DxfLayoutSpec { name: "Layout1".into(), width, height, paper_name }];
    build_dxf_multi(
        width,
        height,
        &layouts,
        &[],
        |_, _, _, _| {},
        |out, fx, _| emit_entities(out, fx),
        |_, _, _, _, _| {},
    )
}

/// The drawing as an AutoCAD 2013 DXF document with reusable `BLOCK`/`INSERT` definitions for symbols.
pub fn to_dxf(drawing: &Drawing) -> String {
    let frame = Frame::of(drawing);
    let (block_specs, sym_instances) = extract_drawing_symbol_blocks(drawing, &frame);
    let block_names: Vec<String> = block_specs.iter().map(|b| b.name.clone()).collect();
    let layouts = [DxfLayoutSpec {
        name: "Layout1".into(),
        width: frame.width,
        height: frame.height,
        paper_name: "A3",
    }];
    build_dxf_multi(
        frame.width,
        frame.height,
        &layouts,
        &block_names,
        |out, fx, bi, br_h| {
            let prev_owner = out.owner;
            let prev_paper = out.in_paper;
            out.owner = br_h;
            out.in_paper = false;
            emit_local_block_prims(out, fx, &block_specs[bi]);
            out.owner = prev_owner;
            out.in_paper = prev_paper;
        },
        |body, fx, block_handles| {
            entities(body, fx, &frame, drawing, &sym_instances, block_handles);
        },
        |_, _, _, _, _| {},
    )
}

fn table_head(o: &mut Out, name: &str, handle: u32, count: usize) {
    o.g(0, "TABLE");
    o.g(2, name);
    o.h(5, handle);
    o.h(330, 0);
    o.g(100, "AcDbSymbolTable");
    o.g(70, count);
}

fn record_head(o: &mut Out, kind: &str, subclass: &str, owner: u32, name: &str) -> u32 {
    let h = o.handle();
    o.g(0, kind);
    o.h(if kind == "DIMSTYLE" { 105 } else { 5 }, h);
    o.h(330, owner);
    o.g(100, "AcDbSymbolTableRecord");
    o.g(100, subclass);
    o.g(2, name);
    o.g(70, 0);
    h
}

fn tables(
    o: &mut Out,
    fx: &Fixed,
    width: f64,
    height: f64,
    paper_handles: &[(u32, u32, String)],
    block_handles: &[DxfBlockHandle],
) {
    o.g(0, "SECTION");
    o.g(2, "TABLES");

    table_head(o, "VPORT", fx.t_vport, 1);
    record_head(o, "VPORT", "AcDbViewportTableRecord", fx.t_vport, "*Active");
    o.xy(10, [0.0, 0.0]);
    o.xy(11, [1.0, 1.0]);
    o.xy(12, [width / 2.0, height / 2.0]);
    o.xy(13, [0.0, 0.0]);
    o.xy(14, [0.5, 0.5]);
    o.xy(15, [0.5, 0.5]);
    o.f(16, 0.0);
    o.f(26, 0.0);
    o.f(36, 1.0);
    o.point(17, [0.0, 0.0]);
    o.f(40, height);
    o.f(41, if height > 0.0 { width / height } else { 1.0 });
    o.f(42, 50.0);
    o.f(43, 0.0);
    o.f(44, 0.0);
    o.f(50, 0.0);
    o.f(51, 0.0);
    for (code, v) in [(71, 0), (72, 1000), (73, 1), (74, 3), (75, 0), (76, 0), (77, 0), (78, 0), (281, 0), (65, 1)] {
        o.g(code, v);
    }
    o.f(146, 0.0);
    o.g(0, "ENDTAB");

    table_head(o, "LTYPE", fx.t_ltype, 5);
    for name in ["ByBlock", "ByLayer", "Continuous"] {
        record_head(o, "LTYPE", "AcDbLinetypeTableRecord", fx.t_ltype, name);
        o.g(3, if name == "Continuous" { "Solid line" } else { "" });
        o.g(72, 65);
        o.g(73, 0);
        o.f(40, 0.0);
    }
    // ISO 128 dashed line for the HIDDEN lineweight d: dash 12·d, gap 3·d.
    let d = Layer::Hidden.width();
    record_head(o, "LTYPE", "AcDbLinetypeTableRecord", fx.t_ltype, DASHED);
    o.g(3, "ISO dashed __ __ __");
    o.g(72, 65);
    o.g(73, 2);
    o.f(40, 15.0 * d);
    o.f(49, 12.0 * d);
    o.g(74, 0);
    o.f(49, -3.0 * d);
    o.g(74, 0);
    // ISO 128 dash-dot line for the GRID lineweight gd: dash 24·gd, gap 4·gd, dot 0, gap 4·gd.
    let gd = Layer::Grid.width();
    record_head(o, "LTYPE", "AcDbLinetypeTableRecord", fx.t_ltype, DASHDOT);
    o.g(3, "ISO dash-dot __ . __ .");
    o.g(72, 65);
    o.g(73, 4);
    o.f(40, 32.0 * gd);
    o.f(49, 24.0 * gd);
    o.g(74, 0);
    o.f(49, -4.0 * gd);
    o.g(74, 0);
    o.f(49, 0.0);
    o.g(74, 0);
    o.f(49, -4.0 * gd);
    o.g(74, 0);
    o.g(0, "ENDTAB");

    table_head(o, "LAYER", fx.t_layer, 1 + Layer::ALL.len());
    record_head(o, "LAYER", "AcDbLayerTableRecord", fx.t_layer, "0");
    o.g(62, 7);
    o.g(6, "Continuous");
    o.g(370, -3);
    for layer in Layer::ALL {
        record_head(o, "LAYER", "AcDbLayerTableRecord", fx.t_layer, layer.name());
        o.g(
            62,
            match layer {
                Layer::Hatch => 8,
                Layer::Grid => 9,
                _ => 7,
            },
        );
        if layer == Layer::Grid {
            o.g(420, 0x8a94a0_u32);
        }
        let lt = if layer.dashed() {
            DASHED
        } else if layer.dash_dot() {
            DASHDOT
        } else {
            "Continuous"
        };
        o.g(6, lt);
        o.g(370, lineweight(layer));
    }
    o.g(0, "ENDTAB");

    table_head(o, "STYLE", fx.t_style, 1);
    record_head(o, "STYLE", "AcDbTextStyleTableRecord", fx.t_style, "Standard");
    o.f(40, 0.0);
    o.f(41, 1.0);
    o.f(50, 0.0);
    o.g(71, 0);
    o.f(42, TEXT);
    o.g(3, "txt");
    o.g(4, "");
    o.g(0, "ENDTAB");

    table_head(o, "VIEW", fx.t_view, 0);
    o.g(0, "ENDTAB");
    table_head(o, "UCS", fx.t_ucs, 0);
    o.g(0, "ENDTAB");

    table_head(o, "APPID", fx.t_appid, 2);
    for name in ["ACAD", APP] {
        record_head(o, "APPID", "AcDbRegAppTableRecord", fx.t_appid, name);
    }
    o.g(0, "ENDTAB");

    table_head(o, "DIMSTYLE", fx.t_dimstyle, 1);
    o.g(100, "AcDbDimStyleTable");
    record_head(o, "DIMSTYLE", "AcDbDimStyleTableRecord", fx.t_dimstyle, "Standard");
    o.g(0, "ENDTAB");

    table_head(o, "BLOCK_RECORD", fx.t_block_record, 1 + paper_handles.len() + block_handles.len());
    o.g(0, "BLOCK_RECORD");
    o.h(5, fx.br_model);
    o.h(330, fx.t_block_record);
    o.g(100, "AcDbSymbolTableRecord");
    o.g(100, "AcDbBlockTableRecord");
    o.g(2, "*Model_Space");
    o.h(340, fx.l_model);
    o.g(70, 0);
    o.g(280, 1);
    o.g(281, 0);
    for &(br_h, l_h, ref br_name) in paper_handles {
        o.g(0, "BLOCK_RECORD");
        o.h(5, br_h);
        o.h(330, fx.t_block_record);
        o.g(100, "AcDbSymbolTableRecord");
        o.g(100, "AcDbBlockTableRecord");
        o.g(2, br_name);
        o.h(340, l_h);
        o.g(70, 0);
        o.g(280, 1);
        o.g(281, 0);
    }
    for bh in block_handles {
        o.g(0, "BLOCK_RECORD");
        o.h(5, bh.br_handle);
        o.h(330, fx.t_block_record);
        o.g(100, "AcDbSymbolTableRecord");
        o.g(100, "AcDbBlockTableRecord");
        o.g(2, &bh.name);
        o.g(70, 0);
        o.g(280, 1);
        o.g(281, 0);
    }
    o.g(0, "ENDTAB");
    o.g(0, "ENDSEC");
}

fn emit_block_wrap(o: &mut Out, owner: u32, name: &str, body_fn: impl FnOnce(&mut Out)) {
    let h = o.handle();
    o.g(0, "BLOCK");
    o.h(5, h);
    o.h(330, owner);
    o.g(100, "AcDbEntity");
    o.g(8, "0");
    o.g(100, "AcDbBlockBegin");
    o.g(2, name);
    o.g(70, 0);
    o.point(10, [0.0, 0.0]);
    o.g(3, name);
    o.g(1, "");
    body_fn(o);
    let h = o.handle();
    o.g(0, "ENDBLK");
    o.h(5, h);
    o.h(330, owner);
    o.g(100, "AcDbEntity");
    o.g(8, "0");
    o.g(100, "AcDbBlockEnd");
}

fn blocks(
    o: &mut Out,
    fx: &Fixed,
    paper_handles: &[(u32, u32, String)],
    block_handles: &[DxfBlockHandle],
    emit_block: impl Fn(&mut Out, &Fixed, usize, u32),
    emit_paper: impl Fn(&mut Out, &Fixed, usize, u32, &[DxfBlockHandle]),
) {
    o.g(0, "SECTION");
    o.g(2, "BLOCKS");
    emit_block_wrap(o, fx.br_model, "*Model_Space", |_| {});
    for (i, &(br_h, _, ref br_name)) in paper_handles.iter().enumerate() {
        emit_block_wrap(o, br_h, br_name, |out| {
            // Layout 0 (*Paper_Space) entities belong in SECTION ENTITIES (67 = 1);
            // additional paper layouts (*Paper_Space0, ...) hold their entities inside BLOCK..ENDBLK.
            if i > 0 {
                let prev_owner = out.owner;
                let prev_paper = out.in_paper;
                out.owner = br_h;
                out.in_paper = true;
                emit_paper(out, fx, i, br_h, block_handles);
                out.owner = prev_owner;
                out.in_paper = prev_paper;
            }
        });
    }
    for (bi, bh) in block_handles.iter().enumerate() {
        emit_block_wrap(o, bh.br_handle, &bh.name, |out| {
            let prev_owner = out.owner;
            let prev_paper = out.in_paper;
            out.owner = bh.br_handle;
            out.in_paper = false;
            emit_block(out, fx, bi, bh.br_handle);
            out.owner = prev_owner;
            out.in_paper = prev_paper;
        });
    }
    o.g(0, "ENDSEC");
}

/// The common head of an entity in the currently active owner space/block, with an optional linetype override.
pub(crate) fn entity_head_lt(
    o: &mut Out,
    fx: &Fixed,
    kind: &str,
    layer: Layer,
    linetype: Option<&str>,
    subclass: &str,
) {
    let owner = if o.owner != 0 { o.owner } else { fx.br_model };
    let h = o.handle();
    o.g(0, kind);
    o.h(5, h);
    o.h(330, owner);
    o.g(100, "AcDbEntity");
    if o.in_paper {
        o.g(67, 1);
    }
    o.g(8, layer.name());
    if let Some(lt) = linetype {
        o.g(6, lt);
    }
    o.g(100, subclass);
}

/// The common head of an entity in the currently active owner space/block.
pub(crate) fn entity_head(o: &mut Out, fx: &Fixed, kind: &str, layer: Layer, subclass: &str) {
    entity_head_lt(o, fx, kind, layer, None, subclass);
}

/// Emits an `INSERT` reference to a reusable `BLOCK` definition.
pub(crate) fn insert_block(
    o: &mut Out,
    fx: &Fixed,
    layer: Layer,
    block_name: &str,
    entity: &str,
    at: P2,
    rotation_rad: f64,
) {
    entity_head(o, fx, "INSERT", layer, "AcDbBlockReference");
    o.g(2, block_name);
    o.point(10, at);
    o.f(41, 1.0);
    o.f(42, 1.0);
    o.f(43, 1.0);
    if rotation_rad.abs() > 1e-6 {
        o.f(50, rotation_rad.to_degrees().rem_euclid(360.0));
    }
    xdata(o, entity);
}

/// The XDATA naming the entity shown (always the last groups of an entity).
pub(crate) fn xdata(o: &mut Out, entity: &str) {
    if entity.is_empty() {
        return;
    }
    o.g(1001, APP);
    o.g(1000, string(entity));
}

pub(crate) fn line(o: &mut Out, fx: &Fixed, layer: Layer, entity: &str, a: P2, b: P2) {
    entity_head(o, fx, "LINE", layer, "AcDbLine");
    o.point(10, a);
    o.point(11, b);
    xdata(o, entity);
}

pub(crate) fn line_plain(o: &mut Out, fx: &Fixed, layer: Layer, a: P2, b: P2) {
    entity_head(o, fx, "LINE", layer, "AcDbLine");
    o.point(10, a);
    o.point(11, b);
}

pub(crate) fn closed_polyline(o: &mut Out, fx: &Fixed, layer: Layer, entity: &str, ring: &[P2]) {
    entity_head(o, fx, "LWPOLYLINE", layer, "AcDbPolyline");
    o.g(90, ring.len());
    o.g(70, 1);
    for &p in ring {
        o.xy(10, p);
    }
    xdata(o, entity);
}

pub(crate) fn circle(o: &mut Out, fx: &Fixed, layer: Layer, entity: &str, center: P2, radius: f64) {
    if !(radius > 1e-6) {
        return;
    }
    let lt = if layer.dash_dot() { Some("Continuous") } else { None };
    entity_head_lt(o, fx, "CIRCLE", layer, lt, "AcDbCircle");
    o.point(10, center);
    o.f(40, radius);
    xdata(o, entity);
}

pub(crate) fn arc(
    o: &mut Out,
    fx: &Fixed,
    layer: Layer,
    entity: &str,
    center: P2,
    radius: f64,
    start_angle: f64,
    end_angle: f64,
    dashed: bool,
) {
    let r = radius.abs();
    if !(r > 1e-6) {
        return;
    }
    let sweep = end_angle - start_angle;
    if sweep.abs() >= std::f64::consts::TAU - 1e-5 {
        circle(o, fx, layer, entity, center, r);
        return;
    }
    let (a0, a1) = if sweep >= 0.0 { (start_angle, end_angle) } else { (end_angle, start_angle) };
    let lt = if dashed && !layer.dashed() { Some(DASHED) } else { None };
    entity_head_lt(o, fx, "ARC", layer, lt, "AcDbCircle");
    o.point(10, center);
    o.f(40, r);
    o.g(100, "AcDbArc");
    o.f(50, a0.to_degrees().rem_euclid(360.0));
    o.f(51, a1.to_degrees().rem_euclid(360.0));
    xdata(o, entity);
}

pub(crate) fn mtext_item(
    o: &mut Out,
    fx: &Fixed,
    layer: Layer,
    entity: &str,
    at: P2,
    text: &str,
    height_mm: f64,
    anchor: TextAnchor,
    rotation: f64,
) {
    let attach = match anchor {
        TextAnchor::Left => 4,   // middle left
        TextAnchor::Center => 5, // middle center
        TextAnchor::Right => 6,  // middle right
    };
    entity_head(o, fx, "MTEXT", layer, "AcDbMText");
    o.point(10, at);
    o.f(40, height_mm.max(0.5));
    o.f(41, 0.0);
    o.g(71, attach);
    o.g(72, 1);
    o.g(1, mtext(text));
    o.g(7, "Standard");
    if rotation.abs() > 1e-6 {
        o.point(11, [rotation.cos(), rotation.sin()]);
    }
    xdata(o, entity);
}

enum LocalBlockPrim {
    Line([P2; 2]),
    Arc { center: P2, radius: f64, start_angle: f64, end_angle: f64, dashed: bool },
    Circle { center: P2, radius: f64 },
    Polygon(Vec<P2>),
}

struct LocalBlockSpec {
    name: String,
    layer: Layer,
    prims: Vec<LocalBlockPrim>,
}

fn to_local_pt(p: P2, origin: P2, cos_r: f64, sin_r: f64) -> P2 {
    let dx = p[0] - origin[0];
    let dy = p[1] - origin[1];
    [dx * cos_r + dy * sin_r, -dx * sin_r + dy * cos_r]
}

fn round_q(x: f64) -> i64 {
    (x * 100.0).round() as i64
}

fn local_block_signature(layer: Layer, sym_type: &str, prims: &[LocalBlockPrim]) -> String {
    let mut sig = format!("{}:{sym_type}:", layer.name());
    for p in prims {
        match p {
            LocalBlockPrim::Line([a, b]) => {
                let _ = write!(sig, "L{},{},{},{};", round_q(a[0]), round_q(a[1]), round_q(b[0]), round_q(b[1]));
            }
            LocalBlockPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                let _ = write!(
                    sig,
                    "A{},{},{},{},{},{};",
                    round_q(center[0]),
                    round_q(center[1]),
                    round_q(*radius),
                    round_q(*start_angle * 100.0),
                    round_q(*end_angle * 100.0),
                    u8::from(*dashed),
                );
            }
            LocalBlockPrim::Circle { center, radius } => {
                let _ = write!(sig, "C{},{},{};", round_q(center[0]), round_q(center[1]), round_q(*radius));
            }
            LocalBlockPrim::Polygon(pts) => {
                sig.push('P');
                for pt in pts {
                    let _ = write!(sig, "{},{}|", round_q(pt[0]), round_q(pt[1]));
                }
                sig.push(';');
            }
        }
    }
    sig
}

fn emit_local_block_prims(o: &mut Out, fx: &Fixed, spec: &LocalBlockSpec) {
    for p in &spec.prims {
        match p {
            LocalBlockPrim::Line([a, b]) => line_plain(o, fx, spec.layer, *a, *b),
            LocalBlockPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                arc(o, fx, spec.layer, "", *center, *radius, *start_angle, *end_angle, *dashed);
            }
            LocalBlockPrim::Circle { center, radius } => {
                circle(o, fx, spec.layer, "", *center, *radius);
            }
            LocalBlockPrim::Polygon(pts) => {
                if pts.len() >= 2 {
                    closed_polyline(o, fx, spec.layer, "", pts);
                }
            }
        }
    }
}

fn extract_drawing_symbol_blocks(
    drawing: &Drawing,
    frame: &Frame,
) -> (Vec<LocalBlockSpec>, BTreeMap<usize, usize>) {
    let mut specs: Vec<LocalBlockSpec> = Vec::new();
    let mut sig_to_idx: BTreeMap<String, usize> = BTreeMap::new();
    let mut inst_map: BTreeMap<usize, usize> = BTreeMap::new();

    for (idx, it) in drawing.items.iter().enumerate() {
        let Shape::Symbol { symbol_type, origin, rotation, primitives } = &it.shape else { continue };
        let o_mm = frame.up(*origin);
        let (sr, cr) = rotation.sin_cos();
        let mut local_prims = Vec::new();
        for sp in primitives {
            match sp {
                SymbolPrim::Line([a, b]) => {
                    local_prims.push(LocalBlockPrim::Line([
                        to_local_pt(frame.up(*a), o_mm, cr, sr),
                        to_local_pt(frame.up(*b), o_mm, cr, sr),
                    ]));
                }
                SymbolPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                    local_prims.push(LocalBlockPrim::Arc {
                        center: to_local_pt(frame.up(*center), o_mm, cr, sr),
                        radius: *radius * frame.scale,
                        start_angle: start_angle - rotation,
                        end_angle: end_angle - rotation,
                        dashed: *dashed,
                    });
                }
                SymbolPrim::Circle { center, radius, .. } => {
                    local_prims.push(LocalBlockPrim::Circle {
                        center: to_local_pt(frame.up(*center), o_mm, cr, sr),
                        radius: *radius * frame.scale,
                    });
                }
                SymbolPrim::Polygon { pts, .. } => {
                    if pts.len() >= 2 {
                        local_prims.push(LocalBlockPrim::Polygon(
                            pts.iter().map(|&p| to_local_pt(frame.up(p), o_mm, cr, sr)).collect(),
                        ));
                    }
                }
                SymbolPrim::Text { .. } => {}
            }
        }
        if local_prims.is_empty() {
            continue;
        }
        let sig = local_block_signature(it.layer, symbol_type, &local_prims);
        let bi = if let Some(&existing) = sig_to_idx.get(&sig) {
            existing
        } else {
            let next_i = specs.len();
            let base = sanitize_dxf_name(&symbol_type.to_ascii_uppercase(), "SYM");
            let name = format!("BLK_{base}_{}", next_i + 1);
            specs.push(LocalBlockSpec { name, layer: it.layer, prims: local_prims });
            sig_to_idx.insert(sig, next_i);
            next_i
        };
        inst_map.insert(idx, bi);
    }

    (specs, inst_map)
}

fn entities(
    o: &mut Out,
    fx: &Fixed,
    frame: &Frame,
    drawing: &Drawing,
    sym_instances: &BTreeMap<usize, usize>,
    block_handles: &[DxfBlockHandle],
) {
    let up = |p: P2| frame.up(p);
    let flip = |p: P2| [p[0], frame.height - p[1]];
    // When `drawing.hatch_regions` is populated (every `draw()` call), emit one HATCH per
    // region/layer carrying that layer's material hatch pattern. Otherwise (legacy/manual
    // `Drawing` structs in unit tests), fall back to one `_USER` HATCH per cut entity.
    let use_regions = !drawing.hatch_regions.is_empty();
    let mut hatched_entities: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    let mut cut: BTreeMap<&str, Vec<Vec<P2>>> = BTreeMap::new();
    if use_regions {
        for hr in &drawing.hatch_regions {
            if hr.rings.iter().any(|r| r.len() >= 3) {
                hatched_entities.insert(hr.entity.as_str());
            }
        }
    } else {
        for it in &drawing.items {
            if let (Layer::Cut, Shape::Region(rings)) = (it.layer, &it.shape) {
                let rings = rings.iter().filter(|r| r.len() >= 3).map(|r| r.iter().map(|&p| up(p)).collect());
                cut.entry(it.entity.as_str()).or_default().extend(rings);
            }
        }
        for (entity, rings) in &cut {
            if !rings.is_empty() {
                hatched_entities.insert(*entity);
            }
        }
    }
    for layer in Layer::ALL {
        if layer == Layer::Hatch {
            if use_regions {
                for hr in &drawing.hatch_regions {
                    let rings: Vec<Vec<P2>> =
                        hr.rings.iter().filter(|r| r.len() >= 3).map(|r| r.iter().map(|&p| up(p)).collect()).collect();
                    if !rings.is_empty() {
                        patterned_hatch(o, fx, &hr.entity, &hr.pattern, &rings);
                    }
                }
            } else {
                for (entity, rings) in &cut {
                    if !rings.is_empty() {
                        hatch(o, fx, frame, entity, rings);
                    }
                }
            }
        }
        for (idx, it) in drawing.items.iter().enumerate().filter(|(_, it)| it.layer == layer) {
            match &it.shape {
                Shape::Region(rings) => {
                    for ring in rings.iter().filter(|r| r.len() >= 2) {
                        let ring: Vec<P2> = ring.iter().map(|&p| up(p)).collect();
                        closed_polyline(o, fx, layer, &it.entity, &ring);
                    }
                }
                // The HATCH entity of a cut entity carries its hatch pattern.
                Shape::Lines(_) if layer == Layer::Hatch && hatched_entities.contains(it.entity.as_str()) => {}
                Shape::Lines(segs) => {
                    for seg in segs {
                        line(o, fx, layer, &it.entity, up(seg[0]), up(seg[1]));
                    }
                }
                Shape::Arc { center, radius, start_angle, end_angle, dashed } => {
                    arc(o, fx, layer, &it.entity, up(*center), *radius * frame.scale, *start_angle, *end_angle, *dashed);
                }
                Shape::Circle { center, radius, .. } => {
                    circle(o, fx, layer, &it.entity, up(*center), *radius * frame.scale);
                }
                Shape::Fill { rings, pattern, .. } => {
                    let paper_rings: Vec<Vec<P2>> =
                        rings.iter().filter(|r| r.len() >= 3).map(|r| r.iter().map(|&p| up(p)).collect()).collect();
                    if !paper_rings.is_empty() {
                        patterned_hatch(o, fx, &it.entity, pattern, &paper_rings);
                    }
                }
                Shape::Text { at, text, height_mm, anchor, rotation } => {
                    mtext_item(o, fx, layer, &it.entity, up(*at), text, *height_mm, *anchor, *rotation);
                }
                Shape::Dimension { a, b, text } => {
                    // Dimension marks are built in the SVG's y-down frame and mirrored.
                    let marks = dim_marks(frame.down(*a), frame.down(*b));
                    for [p, q] in &marks.segments {
                        line(o, fx, layer, &it.entity, flip(*p), flip(*q));
                    }
                    let (pos, rot) = drawing
                        .dim_label_overrides
                        .get(&idx)
                        .map(|&(p, r)| (up(p), r))
                        .unwrap_or((flip(marks.text_at), marks.text_rotation));
                    mtext_item(o, fx, layer, &it.entity, pos, text, TEXT, TextAnchor::Center, rot);
                }
                Shape::OffsetDimension { a, b, offset, text } => {
                    let (a_off, b_off) = offset_dim_points(*a, *b, *offset);
                    let marks = offset_dim_marks(frame.down(*a), frame.down(*b), frame.down(a_off), frame.down(b_off));
                    for [p, q] in &marks.segments {
                        line(o, fx, layer, &it.entity, flip(*p), flip(*q));
                    }
                    let (pos, rot) = drawing
                        .dim_label_overrides
                        .get(&idx)
                        .map(|&(p, r)| (up(p), r))
                        .unwrap_or((flip(marks.text_at), marks.text_rotation));
                    mtext_item(o, fx, layer, &it.entity, pos, text, TEXT, TextAnchor::Center, rot);
                }
                Shape::Symbol { origin, rotation, primitives, .. } => {
                    if let Some(&bi) = sym_instances.get(&idx) {
                        insert_block(o, fx, layer, &block_handles[bi].name, &it.entity, up(*origin), *rotation);
                        for sp in primitives {
                            if let SymbolPrim::Text { at, text, height_mm, anchor, rotation } = sp {
                                mtext_item(o, fx, layer, &it.entity, up(*at), text, *height_mm, *anchor, *rotation);
                            }
                        }
                    } else {
                        for sp in primitives {
                            match sp {
                                SymbolPrim::Line([a, b]) => {
                                    line(o, fx, layer, &it.entity, up(*a), up(*b));
                                }
                                SymbolPrim::Arc { center, radius, start_angle, end_angle, dashed } => {
                                    arc(
                                        o,
                                        fx,
                                        layer,
                                        &it.entity,
                                        up(*center),
                                        *radius * frame.scale,
                                        *start_angle,
                                        *end_angle,
                                        *dashed,
                                    );
                                }
                                SymbolPrim::Circle { center, radius, .. } => {
                                    circle(o, fx, layer, &it.entity, up(*center), *radius * frame.scale);
                                }
                                SymbolPrim::Polygon { pts, .. } => {
                                    if pts.len() >= 2 {
                                        let ring: Vec<P2> = pts.iter().map(|&p| up(p)).collect();
                                        closed_polyline(o, fx, layer, &it.entity, &ring);
                                    }
                                }
                                SymbolPrim::Text { at, text, height_mm, anchor, rotation } => {
                                    mtext_item(o, fx, layer, &it.entity, up(*at), text, *height_mm, *anchor, *rotation);
                                }
                            }
                        }
                    }
                }
            }
        }
        if layer == Layer::Symbol && !drawing.symbols.is_empty() {
            for (ent_name, segs) in &drawing.symbols {
                for seg in segs {
                    line(o, fx, Layer::Symbol, ent_name, up(seg[0]), up(seg[1]));
                }
            }
        }
    }
}

/// DXF pattern metadata: `(pattern_name, is_solid, pattern_lines)` where each line is
/// `(angle_deg, base_xy, offset_xy, dashes)`.
fn dxf_pattern_spec(pattern: &str) -> (&'static str, bool, &'static [(f64, [f64; 2], [f64; 2], &'static [f64])]) {
    let lower = pattern.trim().to_ascii_lowercase();
    match lower.as_str() {
        "earth" => {
            return (
                "EARTH",
                false,
                &[
                    (45.0, [0.0, 0.0], [-4.2426406871, 4.2426406871], &[3.0, -3.0]),
                    (45.0, [-0.6363961031, 0.6363961031], [-4.2426406871, 4.2426406871], &[3.0, -3.0]),
                    (45.0, [-1.2727922061, 1.2727922061], [-4.2426406871, 4.2426406871], &[3.0, -3.0]),
                    (-45.0, [2.1213203436, 2.1213203436], [4.2426406871, 4.2426406871], &[3.0, -3.0]),
                    (-45.0, [2.7577164466, 2.7577164466], [4.2426406871, 4.2426406871], &[3.0, -3.0]),
                    (-45.0, [3.3941125497, 3.3941125497], [4.2426406871, 4.2426406871], &[3.0, -3.0]),
                ],
            );
        }
        "brick_elev" => {
            return ("BRICK_ELEV", false, &[(0.0, [0.0, 0.0], [0.0, 2.25], &[])]);
        }
        "slate" => {
            return (
                "SLATE",
                false,
                &[
                    (0.0, [0.0, 0.0], [0.0, 2.8], &[]),
                    (90.0, [0.0, 0.0], [2.8, 2.8], &[2.8, -2.8]),
                ],
            );
        }
        "tile" => {
            return (
                "TILE",
                false,
                &[
                    (0.0, [0.0, 0.0], [0.0, 2.5], &[]),
                    (90.0, [0.0, 0.0], [3.0, 2.5], &[2.5, -2.5]),
                ],
            );
        }
        "wood_elev" => {
            return ("WOOD_ELEV", false, &[(0.0, [0.0, 0.0], [0.0, 2.0], &[])]);
        }
        "concrete_elev" => {
            return ("CONC_ELEV", false, &[(0.0, [0.0, 0.0], [0.0, 6.0], &[4.0, -4.0])]);
        }
        _ => {}
    }
    match crate::normalize_hatch_pattern(pattern) {
        "solid" => ("SOLID", true, &[]),
        "brick" => (
            "BRICK",
            false,
            &[
                (45.0, [0.0, 0.0], [-2.2450640303, 2.2450640303], &[]),
                (45.0, [0.75, 0.0], [-2.2450640303, 2.2450640303], &[]),
            ],
        ),
        "insulation" => (
            "INSUL",
            false,
            &[
                (0.0, [0.0, 0.0], [0.0, 9.525], &[]),
                (0.0, [0.0, 3.175], [0.0, 9.525], &[3.175, -3.175]),
                (0.0, [0.0, 6.35], [0.0, 9.525], &[3.175, -3.175]),
            ],
        ),
        "concrete" => (
            "CONC_PRECAST",
            false,
            &[
                (45.0, [0.0, 0.0], [-2.6940768363, 2.6940768363], &[]),
                (-45.0, [0.0, 0.0], [5.3881536726, 5.3881536726], &[]),
            ],
        ),
        "wood" => ("WOOD", false, &[(0.0, [0.0, 0.0], [0.0, 1.5], &[])]),
        "glass" => ("GLASS", false, &[(60.0, [0.0, 0.0], [-1.5, 2.5980762114], &[])]),
        "steel" => (
            "ANSI32",
            false,
            &[
                (45.0, [0.0, 0.0], [-2.2450640303, 2.2450640303], &[]),
                (45.0, [0.5, 0.0], [-2.2450640303, 2.2450640303], &[]),
            ],
        ),
        _ => ("ANSI31", false, &[(45.0, [0.0, 0.0], [-2.2450640303, 2.2450640303], &[])]),
    }
}

/// A predefined-pattern HATCH filling `rings` (odd parity) on `Layer::Hatch`.
fn patterned_hatch(o: &mut Out, fx: &Fixed, entity: &str, pattern: &str, rings: &[Vec<P2>]) {
    let (dxf_name, is_solid, lines) = dxf_pattern_spec(pattern);
    entity_head(o, fx, "HATCH", Layer::Hatch, "AcDbHatch");
    o.point(10, [0.0, 0.0]);
    o.f(210, 0.0);
    o.f(220, 0.0);
    o.f(230, 1.0);
    o.g(2, dxf_name);
    o.g(70, if is_solid { 1 } else { 0 });
    o.g(71, 0); // not associative
    o.g(91, rings.len());
    for (i, ring) in rings.iter().enumerate() {
        o.g(92, if i == 0 { 2 | 1 } else { 2 });
        o.g(72, 0);
        o.g(73, 1);
        o.g(93, ring.len());
        for &p in ring {
            o.xy(10, p);
        }
        o.g(97, 0);
    }
    o.g(75, 0); // odd parity
    o.g(76, 1); // predefined pattern
    if !is_solid {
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
    }
    o.g(98, 0);
    xdata(o, entity);
}

/// A HATCH of 45° lines filling the rings (odd parity) on HATCH.
fn hatch(o: &mut Out, fx: &Fixed, frame: &Frame, entity: &str, rings: &[Vec<P2>]) {
    entity_head(o, fx, "HATCH", Layer::Hatch, "AcDbHatch");
    o.point(10, [0.0, 0.0]);
    o.f(210, 0.0);
    o.f(220, 0.0);
    o.f(230, 1.0);
    o.g(2, "_USER");
    o.g(70, 0); // pattern fill
    o.g(71, 0); // not associative
    o.g(91, rings.len());
    for (i, ring) in rings.iter().enumerate() {
        o.g(92, if i == 0 { 2 | 1 } else { 2 }); // polyline path (the first one external)
        o.g(72, 0);
        o.g(73, 1);
        o.g(93, ring.len());
        for &p in ring {
            o.xy(10, p);
        }
        o.g(97, 0);
    }
    let spacing = HATCH_SPACING * SCALE;
    let off = spacing * std::f64::consts::FRAC_1_SQRT_2;
    // The drawing's hatch lines pass through the model origin (`hatch_lines`); the pattern's base
    // point is that line family's crossing of the x axis nearest the sheet origin, so the HATCH
    // renders the very lines of the SVG and PDF.
    let origin = frame.up([0.0, 0.0]);
    let base = (origin[0] - origin[1]).rem_euclid(spacing * std::f64::consts::SQRT_2);
    o.g(75, 0); // odd parity
    o.g(76, 0); // user defined
    o.f(52, 45.0);
    o.f(41, spacing);
    o.g(77, 0);
    o.g(78, 1);
    // One pattern line: 53 angle, 43/44 base point, 45/46 offset (not code + 10 pairs).
    o.f(53, 45.0);
    // Base point and offset keep ten decimals so that the line spacing is 1.5 mm, not 1.5001.
    o.g(43, format_args!("{base:.10}"));
    o.f(44, 0.0);
    o.g(45, format_args!("{:.10}", -off));
    o.g(46, format_args!("{:.10}", off));
    o.g(79, 0);
    o.g(98, 0);
    xdata(o, entity);
}

fn objects(
    o: &mut Out,
    fx: &Fixed,
    model_width: f64,
    model_height: f64,
    layouts: &[DxfLayoutSpec],
    paper_handles: &[(u32, u32, String)],
) {
    o.g(0, "SECTION");
    o.g(2, "OBJECTS");
    o.g(0, "DICTIONARY");
    o.h(5, fx.d_root);
    o.h(330, 0);
    o.g(100, "AcDbDictionary");
    o.g(281, 1);
    o.g(3, "ACAD_GROUP");
    o.h(350, fx.d_group);
    o.g(3, "ACAD_LAYOUT");
    o.h(350, fx.d_layout);
    o.g(0, "DICTIONARY");
    o.h(5, fx.d_group);
    o.h(330, fx.d_root);
    o.g(100, "AcDbDictionary");
    o.g(281, 1);
    o.g(0, "DICTIONARY");
    o.h(5, fx.d_layout);
    o.h(330, fx.d_root);
    o.g(100, "AcDbDictionary");
    o.g(281, 1);
    o.g(3, "Model");
    o.h(350, fx.l_model);
    for (spec, &(_, l_h, _)) in layouts.iter().zip(paper_handles.iter()) {
        o.g(3, &spec.name);
        o.h(350, l_h);
    }

    let emit_layout = |o: &mut Out, h: u32, name: &str, model: bool, taborder: usize, br: u32, width: f64, height: f64, paper_name: &str| {
        o.g(0, "LAYOUT");
        o.h(5, h);
        o.h(330, fx.d_layout);
        o.g(100, "AcDbPlotSettings");
        o.g(1, "");
        o.g(4, paper_name);
        o.g(6, "");
        for (code, v) in [(40, 7.5), (41, 20.0), (42, 7.5), (43, 20.0), (44, width), (45, height), (46, 0.0), (47, 0.0), (48, 0.0), (49, 0.0), (140, 0.0), (141, 0.0), (142, 1.0), (143, 1.0)] {
            o.f(code, v);
        }
        o.g(70, if model { 1024 } else { 0 });
        o.g(72, 1);
        o.g(73, 0);
        o.g(74, 5);
        o.g(7, "");
        o.g(75, 16);
        o.g(76, 0);
        o.g(77, 2);
        o.g(78, 300);
        o.f(147, 1.0);
        o.f(148, 0.0);
        o.f(149, 0.0);
        o.g(100, "AcDbLayout");
        o.g(1, name);
        o.g(70, 1);
        o.g(71, taborder);
        o.xy(10, [0.0, 0.0]);
        o.xy(11, [width, height]);
        o.point(12, [0.0, 0.0]);
        // Empty extents.
        o.g(14, "1e+20");
        o.g(24, "1e+20");
        o.g(34, "1e+20");
        o.g(15, "-1e+20");
        o.g(25, "-1e+20");
        o.g(35, "-1e+20");
        o.f(146, 0.0);
        o.point(13, [0.0, 0.0]);
        o.point(16, [1.0, 0.0]);
        o.point(17, [0.0, 1.0]);
        o.g(76, 1);
        o.h(330, br);
    };

    emit_layout(o, fx.l_model, "Model", true, 0, fx.br_model, model_width, model_height, "A3");
    for (i, (spec, &(br_h, l_h, _))) in layouts.iter().zip(paper_handles.iter()).enumerate() {
        emit_layout(o, l_h, &spec.name, false, i + 1, br_h, spec.width, spec.height, spec.paper_name);
    }
    o.g(0, "ENDSEC");
}

/// The DXF lineweight of a layer, 1/100 mm.
pub fn lineweight(layer: Layer) -> i32 {
    (layer.width() * 100.0).round() as i32
}

/// A string value: one line, without control characters.
fn string(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// MTEXT content: `\`, `{` and `}` escaped, one line.
pub(crate) fn mtext(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in string(s).chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Item;

    fn sample() -> Drawing {
        let sq = |x: f64, y: f64, s: f64| vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]];
        Drawing {
            view: "plan:L1@1.2".into(),
            items: vec![
                Item { layer: Layer::Hatch, entity: "W".into(), shape: Shape::Lines(vec![[[0.1, 0.1], [0.3, 0.3]]]) },
                Item { layer: Layer::Hidden, entity: "S".into(), shape: Shape::Lines(vec![[[-1.0, -1.0], [5.0, -1.0]]]) },
                Item { layer: Layer::Cut, entity: "W".into(), shape: Shape::Region(vec![sq(0.0, 0.0, 4.0), sq(1.0, 1.0, 1.0)]) },
                Item { layer: Layer::Dimension, entity: "D".into(), shape: Shape::Dimension { a: [0.0, 0.0], b: [4.0, 0.0], text: "4000".into() } },
            ],
            ..Drawing::default()
        }
    }

    /// The (code, value) pairs of a DXF text.
    fn groups(s: &str) -> Vec<(i32, &str)> {
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len() % 2, 0);
        lines.chunks(2).map(|c| (c[0].trim().parse().unwrap(), c[1])).collect()
    }

    #[test]
    fn handles_are_unique_and_below_the_seed() {
        let s = to_dxf(&sample());
        let g = groups(&s);
        let mut handles: Vec<u32> = g.iter().filter(|(c, _)| *c == 5 || *c == 105).map(|(_, v)| u32::from_str_radix(v, 16).unwrap()).collect();
        let seed = handles.remove(0); // $HANDSEED comes first
        let n = handles.len();
        handles.sort();
        handles.dedup();
        assert_eq!(handles.len(), n, "duplicate handles");
        assert!(handles.iter().all(|&h| h > 0 && h < seed));
        assert_eq!(seed, handles.last().unwrap() + 1);
        assert_eq!(g.last(), Some(&(0, "EOF")));
        assert!(s.contains("  1\nAC1027\n"));
    }

    #[test]
    fn every_entity_names_its_entity_and_holes_are_hatch_paths() {
        let s = to_dxf(&sample());
        let g = groups(&s);
        let start = g.iter().position(|&(c, v)| c == 2 && v == "ENTITIES").unwrap();
        let end = start + g[start..].iter().position(|&(c, v)| c == 0 && v == "ENDSEC").unwrap();
        let mut ents: Vec<Vec<(i32, &str)>> = Vec::new();
        for &gv in &g[start + 1..end] {
            if gv.0 == 0 {
                ents.push(Vec::new());
            }
            ents.last_mut().unwrap().push(gv);
        }
        let kinds: Vec<&str> = ents.iter().map(|e| e[0].1).collect();
        assert_eq!(kinds, ["HATCH", "LINE", "LWPOLYLINE", "LWPOLYLINE", "LINE", "LINE", "LINE", "MTEXT"]);
        for e in &ents {
            let n = e.len();
            assert_eq!(e[n - 2], (1001, APP));
            assert!(["W", "S", "D"].contains(&e[n - 1].1));
            assert!(!e.iter().any(|&(c, _)| c == 370), "per-entity lineweight");
        }
        assert!(ents[0].contains(&(91, "2")) && ents[0].contains(&(1000, "W")));
        assert!(ents[7].contains(&(1, "4000")));
        assert!(s.contains("  2\nHIDDEN\n 70\n0\n 62\n7\n  6\nDASHED\n370\n18\n"));
        assert!(s.contains("  2\nCUT\n 70\n0\n 62\n7\n  6\nContinuous\n370\n50\n"));
    }

    #[test]
    fn the_hatch_pattern_line_uses_its_own_group_codes() {
        let s = to_dxf(&sample());
        let g = groups(&s);
        let at = g.iter().position(|&(c, v)| c == 0 && v == "HATCH").unwrap();
        let end = at + 1 + g[at + 1..].iter().position(|&(c, _)| c == 0).unwrap();
        let h = &g[at..end];
        let p = h.iter().position(|&(c, _)| c == 78).unwrap();
        assert_eq!(h[p].1, "1");
        let codes: Vec<i32> = h[p + 1..p + 7].iter().map(|&(c, _)| c).collect();
        assert_eq!(codes, [53, 43, 44, 45, 46, 79]);
        let v: Vec<f64> = h[p + 1..p + 6].iter().map(|&(_, v)| v.parse().unwrap()).collect();
        let off = HATCH_SPACING * SCALE * std::f64::consts::FRAC_1_SQRT_2;
        assert_eq!(v[0], 45.0);
        assert!((v[3] + off).abs() < 1e-9 && (v[4] - off).abs() < 1e-9);
        // The base point is on the line through the model origin, as the drawing's hatch lines are.
        let period = HATCH_SPACING * SCALE * std::f64::consts::SQRT_2;
        let o = Frame::of(&sample()).up([0.0, 0.0]);
        let k = (v[1] - v[2] - (o[0] - o[1])) / period;
        assert!((k - k.round()).abs() < 1e-6 && (0.0..period).contains(&v[1]) && v[2] == 0.0);
        let mut shifted = sample();
        for it in &mut shifted.items {
            if let Shape::Lines(segs) = &mut it.shape {
                segs.iter_mut().flatten().for_each(|p| p[0] -= 0.37);
            }
        }
        let o = Frame::of(&shifted).up([0.0, 0.0]);
        let s = to_dxf(&shifted);
        let g = groups(&s);
        let at = g.iter().position(|&(c, v)| c == 0 && v == "HATCH").unwrap();
        let b: f64 = g[at..].iter().find(|&&(c, _)| c == 43).unwrap().1.parse().unwrap();
        let k = (b - (o[0] - o[1])) / period;
        assert!((k - k.round()).abs() < 1e-6 && b > 0.0);
        assert_eq!(h[p + 6].1, "0");
        assert_eq!(h[p + 7], (98, "0"));
        assert!(!h.iter().any(|&(c, _)| c == 55 || c == 63 || c == 65), "no code + 10 pattern groups");
    }

    #[test]
    fn xdata_ids_are_written_whole_even_past_255_bytes() {
        let id = "é".repeat(200); // 400 bytes
        let s = to_dxf(&Drawing {
            view: "v".into(),
            items: vec![Item { layer: Layer::Projection, entity: id.clone(), shape: Shape::Lines(vec![[[0.0, 0.0], [1.0, 1.0]]]) }],
            ..Drawing::default()
        });
        assert!(groups(&s).contains(&(1000, id.as_str())));
    }

    #[test]
    fn an_empty_drawing_is_still_a_drawing() {
        let s = to_dxf(&Drawing::default());
        assert!(s.contains("ENTITIES\n  0\nENDSEC\n") && s.contains("OPENBIM") && s.ends_with("  0\nEOF\n"));
        assert_eq!(mtext("a{b}\\c\nd"), "a\\{b\\}\\\\c d");
    }
}
