//! `bim-draw`: 2D drawings of the compiled building (spec/cli.md, "Export, import, drawings").
//!
//! The drawing engine lives in [`bim_model::drawing`] (so that `bim_model::Session` can compute
//! drawings through `bim-incr` alongside the solids); this crate re-exports it unchanged —
//! [`View::parse`] reads a `--view` string, [`draw`] builds the [`Drawing`] of that view from the
//! document and its compiled [`bim_model::Model`], and [`svg::to_svg`] writes it as SVG — and adds
//! [`dxf::to_dxf`] and [`pdf::to_pdf`], which write it as DXF (AutoCAD 2013) and PDF 1.7 on the
//! same paper frame, and [`SvgQuery`], the memoized SVG rendering of an incremental session's view.

#![forbid(unsafe_code)]

pub mod dxf;
pub mod pdf;
pub mod sheet;

use std::sync::Arc;

pub use bim_model::drawing::{
    apply_provider_2d, draw, draw_with_provider, format_area, format_elevation, format_length,
    hatch_lines, hatch_lines_for_pattern, inside, normalize_hatch_pattern, parse_disciplines,
    parse_scale_denom, project_display_units, view_bounds, Drawing, HatchRegion, Item, Layer,
    LayerDef, LineStyle, PathSegment, Shape, SymbolPrim, SymbolText, TextAnchor,
    VectorDimensionSegment, VectorDrawing, VectorPrimitive, View, ViewError, ViewKind, ViewSpec,
    P2, SCALE,
};
pub use bim_model::extension::{CustomMeshData, GeometryProvider};
pub(crate) use bim_model::drawing::HATCH_SPACING;

/// Format-agnostic typed 2D vector IR and JSON serializer/parser (`bim_model::drawing::ir`).
pub mod ir {
    pub use bim_model::drawing::ir::*;
}

/// The paper frame shared by the writers ([`bim_model::drawing::paper`]).
mod paper {
    pub use bim_model::drawing::paper::*;
}

/// SVG output of a [`Drawing`].
pub mod svg {
    pub use bim_model::drawing::svg::to_svg;
}

/// The SVG of a registered view of a [`bim_model::Session`], as a `bim-incr` query over the
/// session's database: it re-renders only when the view's drawing
/// ([`bim_model::drawing::ViewQuery`]) changed.
pub struct SvgQuery;

impl bim_incr::Query for SvgQuery {
    type Key = String;
    type Value = Arc<String>;
    fn execute(db: &bim_incr::Db, view: &String) -> Arc<String> {
        match db.get::<bim_model::drawing::ViewQuery>(view).as_ref() {
            Some(drawing) => Arc::new(svg::to_svg(drawing)),
            None => Arc::new(String::new()),
        }
    }
}

/// The SVG of `view` drawn from the current state of `session`, memoized in the session's
/// database. `None` when the view string is invalid for the session's document.
pub fn session_svg(session: &bim_model::Session, view: &str) -> Option<String> {
    let db = session.db();
    db.get::<bim_model::drawing::ViewQuery>(&view.to_string()).as_ref().as_ref()?;
    Some(db.get::<SvgQuery>(&view.to_string()).as_ref().as_str().to_string())
}

#[cfg(test)]
mod tests;
