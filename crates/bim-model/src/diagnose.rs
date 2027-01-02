//! Structured `GeometryDiagnostic` emission for entities whose geometry cannot compile
//! (spec/schema.md). Never silently drop invalid/degenerate entities via `Option::None`.

use bim_doc::{Entity, Value};

use crate::build::{elevation, num, num_list, num_or, ring, target, Cx};
use crate::{entity_name, GeometryDiagnostic};

fn diag(e: &Entity, code: &str, prop: Option<&str>, message: String) -> GeometryDiagnostic {
    GeometryDiagnostic {
        entity: entity_name(e),
        code: code.to_string(),
        prop: prop.map(str::to_string),
        message,
    }
}

fn check_ref(cx: &Cx, e: &Entity, key: &str, expected: &str) -> Option<GeometryDiagnostic> {
    match e.props.get(key) {
        None => Some(diag(
            e,
            "geom.missing_ref",
            Some(key),
            format!("{} `{}` is missing required reference `{key}` ({expected})", e.kind, entity_name(e)),
        )),
        Some(Value::Ref(id)) => match cx.get(*id) {
            None => Some(diag(
                e,
                "geom.dangling_ref",
                Some(key),
                format!("{} `{}` references missing entity for `{key}`", e.kind, entity_name(e)),
            )),
            Some(t) if t.kind != expected => Some(diag(
                e,
                "geom.wrong_ref_kind",
                Some(key),
                format!(
                    "{} `{}` prop `{key}` must reference {expected}, got {}",
                    e.kind,
                    entity_name(e),
                    t.kind
                ),
            )),
            Some(_) => None,
        },
        Some(_) => Some(diag(
            e,
            "geom.invalid_prop",
            Some(key),
            format!("{} `{}` prop `{key}` must be a Ref to {expected}", e.kind, entity_name(e)),
        )),
    }
}

fn check_boundary(e: &Entity, key: &str) -> Option<GeometryDiagnostic> {
    match e.props.get(key) {
        None => Some(diag(
            e,
            "geom.missing_prop",
            Some(key),
            format!("{} `{}` is missing `{key}`", e.kind, entity_name(e)),
        )),
        Some(v) => {
            if ring(Some(v)).is_none() {
                Some(diag(
                    e,
                    "geom.degenerate_boundary",
                    Some(key),
                    format!("{} `{}` has a degenerate or malformed `{key}` polygon", e.kind, entity_name(e)),
                ))
            } else {
                None
            }
        }
    }
}

/// Diagnoses why a buildable entity in `ELEMENT_KINDS` (or extension kind with geometry) returned
/// `None` from `build::element`. Always returns at least one diagnostic for genuinely invalid
/// entities; metadata-only `Site` entities (without terrain props) return an empty vector.
pub(crate) fn diagnose_missing(cx: &Cx, e: &Entity) -> Vec<GeometryDiagnostic> {
    let name = entity_name(e);
    let mut out = Vec::new();
    match e.kind.as_str() {
        "Wall" => {
            if let Some(d) = check_ref(cx, e, "level", "Level") {
                out.push(d);
            } else if elevation(cx, e, "level").is_none() {
                out.push(diag(e, "geom.invalid_level", Some("level"), format!("Wall `{name}` level has no valid elevation")));
            }
            if let Some(d) = check_ref(cx, e, "type", "WallType") {
                out.push(d);
            } else if let Some(wt) = target(cx, e, "type", "WallType") {
                let thick = num_list(wt.props.get("layer_thickness"));
                match thick {
                    None => out.push(diag(
                        e,
                        "geom.invalid_wall_type",
                        Some("type"),
                        format!("Wall `{name}` WallType is missing valid `layer_thickness`"),
                    )),
                    Some(ts) => {
                        if ts.is_empty() || ts.iter().any(|&t| t < 0.0) || !(ts.iter().sum::<f64>() > 0.0) {
                            out.push(diag(
                                e,
                                "geom.invalid_wall_type",
                                Some("type"),
                                format!("Wall `{name}` WallType has zero or negative total thickness"),
                            ));
                        }
                    }
                }
                if let Some(Value::List(ms)) = wt.props.get("layer_material") {
                    for v in ms {
                        let ok = match v {
                            Value::Ref(id) => cx.get(*id).map_or(true, |t| t.kind == "Material"),
                            _ => false,
                        };
                        if !ok {
                            out.push(diag(
                                e,
                                "geom.invalid_wall_type",
                                Some("layer_material"),
                                format!("Wall `{name}` WallType `layer_material` contains non-Material entry"),
                            ));
                            break;
                        }
                    }
                }
            }
            match (num(cx, e, "x1"), num(cx, e, "y1"), num(cx, e, "x2"), num(cx, e, "y2")) {
                (Some(x1), Some(y1), Some(x2), Some(y2)) => {
                    let len = ((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt();
                    if !(len > 1e-9) {
                        out.push(diag(
                            e,
                            "geom.degenerate_wall",
                            Some("x2"),
                            format!("Wall `{name}` has zero length"),
                        ));
                    }
                }
                _ => out.push(diag(
                    e,
                    "geom.missing_prop",
                    Some("x1"),
                    format!("Wall `{name}` is missing finite endpoint coordinates"),
                )),
            }
            match num(cx, e, "height") {
                Some(h) if h > 0.0 => {}
                Some(h) => out.push(diag(
                    e,
                    "geom.invalid_height",
                    Some("height"),
                    format!("Wall `{name}` height {h} must be positive"),
                )),
                None => out.push(diag(
                    e,
                    "geom.missing_prop",
                    Some("height"),
                    format!("Wall `{name}` is missing finite `height`"),
                )),
            }
            if let Some(d) = crate::build::diagnose_wall_v4(cx, e) {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Wall `{name}` geometry could not compile")));
            }
        }
        "Opening" => {
            if let Some(d) = check_ref(cx, e, "host", "Wall") {
                out.push(d);
            } else if let Some(host) = target(cx, e, "host", "Wall") {
                if cx.db.get::<crate::query::WallInput>(&host.id).is_none() {
                    out.push(diag(
                        e,
                        "geom.invalid_host",
                        Some("host"),
                        format!("Opening `{name}` host Wall `{}` could not compile", entity_name(&host)),
                    ));
                }
            }
            for key in ["offset", "sill", "width", "height"] {
                match num(cx, e, key) {
                    Some(x) if (key == "width" || key == "height") && !(x > 0.0) => {
                        out.push(diag(e, "geom.invalid_opening", Some(key), format!("Opening `{name}` `{key}` must be positive")));
                    }
                    Some(x) if x < 0.0 => {
                        out.push(diag(e, "geom.invalid_opening", Some(key), format!("Opening `{name}` `{key}` must be non-negative")));
                    }
                    None => out.push(diag(e, "geom.missing_prop", Some(key), format!("Opening `{name}` is missing finite `{key}`"))),
                    _ => {}
                }
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Opening `{name}` geometry could not compile")));
            }
        }
        "Slab" => {
            if let Some(d) = check_ref(cx, e, "level", "Level") {
                out.push(d);
            } else if elevation(cx, e, "level").is_none() {
                out.push(diag(e, "geom.invalid_level", Some("level"), format!("Slab `{name}` level has no valid elevation")));
            }
            if let Some(d) = check_boundary(e, "boundary") {
                out.push(d);
            }
            match num(cx, e, "thickness") {
                Some(t) if t > 0.0 => {}
                Some(t) => out.push(diag(e, "geom.invalid_thickness", Some("thickness"), format!("Slab `{name}` thickness {t} must be positive"))),
                None => out.push(diag(e, "geom.missing_prop", Some("thickness"), format!("Slab `{name}` is missing finite `thickness`"))),
            }
            if let Some(d) = crate::build::diagnose_slab_v4(cx, e) {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Slab `{name}` geometry could not compile")));
            }
        }
        "Column" => {
            if let Some(d) = check_ref(cx, e, "base", "Level") {
                out.push(d);
            }
            if let Some(d) = check_ref(cx, e, "top", "Level") {
                out.push(d);
            }
            if let (Some(zb), Some(zt)) = (elevation(cx, e, "base"), elevation(cx, e, "top")) {
                if !(zt > zb) {
                    out.push(diag(e, "geom.invalid_height", Some("top"), format!("Column `{name}` top ({zt}) must exceed base ({zb})")));
                }
            }
            for key in ["section_b", "section_h"] {
                if !matches!(num(cx, e, key), Some(x) if x > 0.0) {
                    out.push(diag(e, "geom.invalid_prop", Some(key), format!("Column `{name}` `{key}` must be positive")));
                }
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Column `{name}` geometry could not compile")));
            }
        }
        "Beam" => {
            if let Some(d) = check_ref(cx, e, "level", "Level") {
                out.push(d);
            }
            if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (num(cx, e, "x1"), num(cx, e, "y1"), num(cx, e, "x2"), num(cx, e, "y2")) {
                if !(((x2 - x1).powi(2) + (y2 - y1).powi(2)).sqrt() > 1e-9) {
                    out.push(diag(e, "geom.degenerate_beam", Some("x2"), format!("Beam `{name}` has zero length")));
                }
            } else {
                out.push(diag(e, "geom.missing_prop", Some("x1"), format!("Beam `{name}` is missing finite endpoint coordinates")));
            }
            for key in ["section_b", "section_h"] {
                if !matches!(num(cx, e, key), Some(x) if x > 0.0) {
                    out.push(diag(e, "geom.invalid_prop", Some(key), format!("Beam `{name}` `{key}` must be positive")));
                }
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Beam `{name}` geometry could not compile")));
            }
        }
        "RoofPlane" => {
            if let Some(d) = check_ref(cx, e, "roof", "Roof") {
                out.push(d);
            }
            if let Some(d) = check_boundary(e, "boundary") {
                out.push(d);
            }
            if !matches!(num(cx, e, "slope"), Some(s) if s >= 0.0) {
                out.push(diag(e, "geom.invalid_prop", Some("slope"), format!("RoofPlane `{name}` `slope` must be non-negative")));
            }
            if !matches!(num(cx, e, "thickness"), Some(t) if t > 0.0) {
                out.push(diag(e, "geom.invalid_thickness", Some("thickness"), format!("RoofPlane `{name}` `thickness` must be positive")));
            }
            if let Some(d) = crate::roof_stair::diagnose_roof_plane_v4(cx, e) {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("RoofPlane `{name}` geometry could not compile")));
            }
        }
        "Roof" => {
            if let Some(d) = check_ref(cx, e, "level", "Level") {
                out.push(d);
            } else {
                let planes = cx.db.input::<crate::query::RoofPlanesOfInput>(&e.id).unwrap_or_default();
                if planes.is_empty() {
                    out.push(diag(e, "geom.empty_roof", None, format!("Roof `{name}` has no valid RoofPlane children")));
                }
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Roof `{name}` geometry could not compile")));
            }
        }
        "Site" => {
            let has_verts = e.props.contains_key("terrain_vertices");
            let has_tris = e.props.contains_key("terrain_triangles");
            if has_verts || has_tris {
                let verts = num_list(e.props.get("terrain_vertices"));
                let tris = num_list(e.props.get("terrain_triangles"));
                match (verts, tris) {
                    (Some(v), Some(t)) if v.len() >= 9 && v.len() % 3 == 0 && t.len() >= 3 && t.len() % 3 == 0 => {
                        let nv = v.len() / 3;
                        if t.iter().any(|&i| i < 0.0 || i.fract() != 0.0 || (i as usize) >= nv) {
                            out.push(diag(
                                e,
                                "geom.invalid_terrain",
                                Some("terrain_triangles"),
                                format!("Site `{name}` terrain_triangles index out of bounds"),
                            ));
                        }
                    }
                    _ => out.push(diag(
                        e,
                        "geom.invalid_terrain",
                        Some("terrain_vertices"),
                        format!("Site `{name}` has incomplete or degenerate terrain mesh"),
                    )),
                }
            }
        }
        "Segment" => {
            let pf = check_ref(cx, e, "from", "Port");
            let pt = check_ref(cx, e, "to", "Port");
            if let Some(d) = pf {
                out.push(d);
            }
            if let Some(d) = pt {
                out.push(d);
            }
            if out.is_empty() {
                if let (Some(a), Some(b)) = (target(cx, e, "from", "Port"), target(cx, e, "to", "Port")) {
                    if let (Some(x1), Some(y1), Some(z1), Some(x2), Some(y2), Some(z2)) = (
                        num(cx, &a, "x"), num(cx, &a, "y"), num(cx, &a, "z"),
                        num(cx, &b, "x"), num(cx, &b, "y"), num(cx, &b, "z"),
                    ) {
                        if !(((x2 - x1).powi(2) + (y2 - y1).powi(2) + (z2 - z1).powi(2)).sqrt() > 1e-9) {
                            out.push(diag(e, "geom.degenerate_segment", Some("to"), format!("Segment `{name}` has zero length")));
                        }
                    } else {
                        out.push(diag(e, "geom.missing_prop", Some("from"), format!("Segment `{name}` endpoint Port is missing finite x/y/z")));
                    }
                }
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Segment `{name}` geometry could not compile")));
            }
        }
        "Foundation" => {
            match e.props.get("kind") {
                Some(Value::Text(k)) if k == "strip" => {
                    if let Some(d) = check_ref(cx, e, "host", "Wall") {
                        out.push(d);
                    }
                }
                Some(Value::Text(k)) if k == "pad" => {
                    if let Some(d) = check_ref(cx, e, "host", "Column") {
                        out.push(d);
                    }
                }
                _ => out.push(diag(e, "geom.invalid_prop", Some("kind"), format!("Foundation `{name}` kind must be `strip` or `pad`"))),
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Foundation `{name}` geometry could not compile")));
            }
        }
        "CurtainWall" => {
            if let Some(d) = check_ref(cx, e, "level", "Level") {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("CurtainWall `{name}` geometry could not compile")));
            }
        }
        "Stair" => {
            if let Some(d) = check_ref(cx, e, "base", "Level") {
                out.push(d);
            }
            if let Some(d) = check_ref(cx, e, "top", "Level") {
                out.push(d);
            }
            if let (Some(zb), Some(zt)) = (elevation(cx, e, "base"), elevation(cx, e, "top")) {
                if !(zt > zb) {
                    out.push(diag(e, "geom.invalid_height", Some("top"), format!("Stair `{name}` top ({zt}) must exceed base ({zb})")));
                }
            }
            if out.is_empty() {
                out.push(diag(e, "geom.empty_stair", None, format!("Stair `{name}` produced no solid geometry")));
            }
        }
        "StairFlight" => {
            if let Some(d) = check_ref(cx, e, "stair", "Stair") {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("StairFlight `{name}` geometry could not compile")));
            }
        }
        "StairLanding" => {
            if let Some(d) = check_ref(cx, e, "stair", "Stair") {
                out.push(d);
            }
            if let Some(d) = check_boundary(e, "boundary") {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("StairLanding `{name}` geometry could not compile")));
            }
        }
        "Railing" => {
            if e.props.get("stair").is_none() && e.props.get("path").is_none() {
                out.push(diag(e, "geom.missing_prop", Some("path"), format!("Railing `{name}` requires either `stair` or `path`")));
            } else {
                out.push(diag(e, "geom.compile_failed", None, format!("Railing `{name}` geometry could not compile")));
            }
        }
        "Ramp" => {
            if let Some(d) = check_ref(cx, e, "base", "Level") {
                out.push(d);
            }
            if let Some(d) = check_ref(cx, e, "top", "Level") {
                out.push(d);
            }
            if let (Some(zb), Some(zt)) = (elevation(cx, e, "base"), elevation(cx, e, "top")) {
                if !(zt > zb) {
                    out.push(diag(e, "geom.invalid_height", Some("top"), format!("Ramp `{name}` top ({zt}) must exceed base ({zb})")));
                }
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Ramp `{name}` geometry could not compile")));
            }
        }
        "Chimney" => {
            if let Some(d) = check_ref(cx, e, "level", "Level") {
                out.push(d);
            }
            if e.props.get("top").is_none() && num(cx, e, "height").is_none() {
                out.push(diag(e, "geom.missing_prop", Some("height"), format!("Chimney `{name}` requires `top` or `height`")));
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Chimney `{name}` geometry could not compile")));
            }
        }
        "Furniture" => {
            if let Some(d) = check_ref(cx, e, "level", "Level") {
                out.push(d);
            }
            if let Some(d) = check_ref(cx, e, "product", "Product") {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("Furniture `{name}` geometry could not compile")));
            }
        }
        "Shape" => {
            // A Shape referenced by a ComponentDefinition is intentionally not placed itself.
            if !*cx.db.get::<crate::query::IsDefinitionShape>(&e.id) {
                if let Some(Value::List(verts)) = e.props.get("vertices") {
                    if !verts.is_empty() {
                        out.push(diag(e, "geom.compile_failed", None, format!("Shape `{name}` geometry could not compile")));
                    }
                }
            }
        }
        "ComponentInstance" => {
            if let Some(d) = check_ref(cx, e, "definition", "ComponentDefinition") {
                out.push(d);
            }
            if out.is_empty() {
                out.push(diag(e, "geom.compile_failed", None, format!("ComponentInstance `{name}` geometry could not compile")));
            }
        }
        _ => {
            let _ = num_or;
        }
    }
    out
}

/// Checks auxiliary non-element geometry entities (`SlabOpening`, `RoofOpening`) for missing
/// hosts or degenerate boundaries so invalid voids never vanish silently.
pub(crate) fn diagnose_auxiliary(cx: &Cx, e: &Entity) -> Vec<GeometryDiagnostic> {
    let mut out = Vec::new();
    match e.kind.as_str() {
        "SlabOpening" => {
            if let Some(d) = check_ref(cx, e, "host", "Slab") {
                out.push(d);
            }
            if let Some(d) = check_boundary(e, "boundary") {
                out.push(d);
            }
        }
        "RoofOpening" => {
            match e.props.get("host") {
                None => out.push(diag(
                    e,
                    "geom.missing_ref",
                    Some("host"),
                    format!("RoofOpening `{}` is missing required reference `host`", entity_name(e)),
                )),
                Some(Value::Ref(id)) => match cx.get(*id) {
                    None => out.push(diag(
                        e,
                        "geom.dangling_ref",
                        Some("host"),
                        format!("RoofOpening `{}` references missing entity for `host`", entity_name(e)),
                    )),
                    Some(t) if t.kind != "Roof" && t.kind != "RoofPlane" => out.push(diag(
                        e,
                        "geom.wrong_ref_kind",
                        Some("host"),
                        format!("RoofOpening `{}` host must be Roof or RoofPlane, got {}", entity_name(e), t.kind),
                    )),
                    Some(_) => {}
                },
                Some(_) => out.push(diag(
                    e,
                    "geom.invalid_prop",
                    Some("host"),
                    format!("RoofOpening `{}` host must be a Ref", entity_name(e)),
                )),
            }
            if let Some(d) = check_boundary(e, "boundary") {
                out.push(d);
            }
        }
        "GradingPad" => {
            if let Some(d) = check_ref(cx, e, "site", "Site") {
                out.push(d);
            } else if let Some(site_ent) = target(cx, e, "site", "Site") {
                if cx.db.get::<crate::query::GradedSite>(&site_ent.id).is_none() {
                    out.push(diag(
                        e,
                        "geom.invalid_site",
                        Some("site"),
                        format!("GradingPad `{}` target Site `{}` has no valid terrain mesh", entity_name(e), entity_name(&site_ent)),
                    ));
                }
            }
            if let Some(d) = check_boundary(e, "boundary") {
                out.push(d);
            }
            if num(cx, e, "elevation").is_none() {
                out.push(diag(
                    e,
                    "geom.missing_prop",
                    Some("elevation"),
                    format!("GradingPad `{}` is missing finite `elevation`", entity_name(e)),
                ));
            }
            if let Some(bs) = e.props.get("batter_slope") {
                let ok = matches!(bs, Value::Num(x) if x.is_finite() && *x > 0.0);
                if !ok {
                    out.push(diag(
                        e,
                        "geom.invalid_prop",
                        Some("batter_slope"),
                        format!("GradingPad `{}` `batter_slope` must be positive and finite", entity_name(e)),
                    ));
                }
            }
        }
        _ => {}
    }
    out
}
