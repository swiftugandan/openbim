use std::sync::Mutex;

use bim_doc::{Document, EntityId, Op, Value};
use bim_model::clash;
use bim_model::query::{
    stratum_of_query_name, ChimneyFootprint, ElementSolid, FoundationFootprint,
    HostInterfaceGraphQuery, MepRiserFootprint, PenetratorIndex, RampFootprint, ResolvedParams,
    RoofPlaneAutoVoids2D, RoofPlaneRawFootprint, RoofPlaneRawRegions2D, SiteTerrainSurface,
    SlabAutoVoids2D, SlabRawFootprint, StairVoidFootprint, WallLayers, WallOuterLeafFootprint,
};
use bim_model::{poly_bool_calls, InterfaceKind, Model, Session};

static BOOL_LOCK: Mutex<()> = Mutex::new(());

fn id(s: &str) -> EntityId {
    EntityId::derive(s)
}

fn n(x: f64) -> Value {
    Value::Num(x)
}

fn r(s: &str) -> Value {
    Value::Ref(id(s))
}

fn t(s: &str) -> Value {
    Value::Text(s.to_string())
}

fn nl(xs: &[f64]) -> Value {
    Value::List(xs.iter().copied().map(n).collect())
}

fn add(doc: &mut Document, name: &str, kind: &str, props: &[(&str, Value)]) {
    let eid = id(name);
    doc.apply(Op::Create { id: eid, kind: kind.to_string() }).unwrap();
    doc.apply(Op::Set { id: eid, key: "_name".to_string(), value: t(name) }).unwrap();
    doc.apply(Op::Set {
        id: eid,
        key: "_schema".to_string(),
        value: n(f64::from(Document::SCHEMA_VERSION)),
    })
    .unwrap();
    for (k, v) in props {
        doc.apply(Op::Set { id: eid, key: (*k).to_string(), value: v.clone() }).unwrap();
    }
}

fn a16(radius: f64) -> f64 {
    8.0 * (std::f64::consts::PI / 8.0).sin() * radius * radius
}

/// Comprehensive fixture exercising Strata 1, 2, and 3 with ZERO `SlabOpening` / `RoofOpening`
/// entities for penetrators.
fn full_auto_void_doc() -> Document {
    let mut doc = Document::new();
    add(&mut doc, "L0", "Level", &[("elevation", n(0.0))]);
    add(&mut doc, "L1", "Level", &[("elevation", n(3.0))]);
    add(&mut doc, "L2", "Level", &[("elevation", n(6.0))]);
    add(&mut doc, "M_BRICK", "Material", &[("name", t("brick")), ("conductivity", n(0.7))]);
    add(&mut doc, "M_CONC", "Material", &[("name", t("concrete")), ("conductivity", n(1.4))]);
    add(
        &mut doc,
        "WT_EXT",
        "WallType",
        &[
            ("layer_thickness", nl(&[0.10, 0.20])),
            ("layer_material", Value::List(vec![r("M_BRICK"), r("M_CONC")])),
            ("layer_role", Value::List(vec![t("cladding"), t("core")])),
        ],
    );

    // Site earth solid spanning z in [-2.0, -0.5]
    add(
        &mut doc,
        "SITE",
        "Site",
        &[
            ("name", t("plot")),
            ("earth_depth", n(1.5)),
            ("terrain_vertices", nl(&[-5.0, -5.0, -0.5, 25.0, -5.0, -0.5, 25.0, 20.0, -0.5, -5.0, 20.0, -0.5])),
            ("terrain_triangles", nl(&[0.0, 1.0, 2.0, 0.0, 2.0, 3.0])),
        ],
    );

    // Basement wall embedded into Site + strip foundation
    add(
        &mut doc,
        "W_BASE",
        "Wall",
        &[
            ("level", r("L0")),
            ("base_offset", n(-1.0)),
            ("type", r("WT_EXT")),
            ("x1", n(0.0)),
            ("y1", n(0.0)),
            ("x2", n(12.0)),
            ("y2", n(0.0)),
            ("height", n(4.0)),
        ],
    );
    add(
        &mut doc,
        "FND_BASE",
        "Foundation",
        &[
            ("kind", t("strip")),
            ("host", r("W_BASE")),
            ("width", n(0.6)),
            ("depth", n(0.0)),
            ("thickness", n(0.3)),
        ],
    );
    // Exterior wall on L0 with a window
    add(
        &mut doc,
        "W_NORTH",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_EXT")),
            ("x1", n(0.0)),
            ("y1", n(8.0)),
            ("x2", n(12.0)),
            ("y2", n(8.0)),
            ("height", n(3.0)),
        ],
    );
    add(
        &mut doc,
        "WIN_1",
        "Opening",
        &[
            ("host", r("W_NORTH")),
            ("kind", t("window")),
            ("offset", n(5.0)),
            ("sill", n(0.9)),
            ("width", n(1.5)),
            ("height", n(1.4)),
        ],
    );

    // Upper floor slab S1: 12 x 8 m, thickness 0.2 m (z in [2.8, 3.0]), shifted clear of W_BASE/W_NORTH outer leaves
    add(
        &mut doc,
        "S1",
        "Slab",
        &[
            ("level", r("L1")),
            ("thickness", n(0.2)),
            ("boundary", nl(&[0.5, 0.5, 11.5, 0.5, 11.5, 7.5, 0.5, 7.5])),
        ],
    );

    // Sloped RoofPlane RP1 above S1 (eave z=5.0 at y=0.5, slope=0.25 along +y, thickness=0.2)
    add(
        &mut doc,
        "ROOF",
        "Roof",
        &[
            ("level", r("L2")),
            ("fascia_depth", n(0.0)),
            ("soffit_width", n(0.0)),
            ("gutter", Value::Bool(false)),
            ("ridge_cap", Value::Bool(false)),
        ],
    );
    add(
        &mut doc,
        "RP1",
        "RoofPlane",
        &[
            ("roof", r("ROOF")),
            ("boundary", nl(&[0.5, 0.5, 11.5, 0.5, 11.5, 7.5, 0.5, 7.5])),
            ("slope", n(0.25)),
            ("angle", n(std::f64::consts::FRAC_PI_2)),
            ("thickness", n(0.2)),
            ("eave_elevation", n(-1.0)),
        ],
    );

    // 1. Chimney penetrating S1 and RP1 (0.8 x 0.6 m, z in [0, 9.0]) — NO manual SlabOpening/RoofOpening!
    add(
        &mut doc,
        "CH1",
        "Chimney",
        &[
            ("level", r("L0")),
            ("height", n(9.0)),
            ("x", n(2.0)),
            ("y", n(2.0)),
            ("width", n(0.8)),
            ("depth", n(0.6)),
            ("flashing", Value::Bool(true)),
        ],
    );

    // 2. Standalone Stair penetrating S1 (run = 10 * 0.28 = 2.8 m, width = 1.0 m, z in [0, 3.0])
    add(
        &mut doc,
        "ST1",
        "Stair",
        &[
            ("base", r("L0")),
            ("top", r("L1")),
            ("x", n(4.0)),
            ("y", n(2.0)),
            ("angle", n(0.0)),
            ("width", n(1.0)),
            ("riser_count", n(10.0)),
            ("tread", n(0.28)),
        ],
    );

    // 3. Vertical round MEP riser penetrating S1 and RP1 (diameter = 0.2 m, z in [0.5, 8.0])
    add(&mut doc, "SYS", "MepSystem", &[("service", t("cold_water")), ("medium", t("water"))]);
    add(&mut doc, "PR_BOT", "Port", &[("system", r("SYS")), ("x", n(8.5)), ("y", n(3.0)), ("z", n(0.5))]);
    add(&mut doc, "PR_TOP", "Port", &[("system", r("SYS")), ("x", n(8.5)), ("y", n(3.0)), ("z", n(8.0))]);
    add(
        &mut doc,
        "RISER_ROUND",
        "Segment",
        &[
            ("system", r("SYS")),
            ("from", r("PR_BOT")),
            ("to", r("PR_TOP")),
            ("shape", t("round")),
            ("diameter", n(0.2)),
        ],
    );

    // 4. Vertical rectangular MEP duct riser penetrating S1 (0.4 x 0.3 m, z in [0.5, 4.0])
    add(&mut doc, "PD_BOT", "Port", &[("system", r("SYS")), ("x", n(10.0)), ("y", n(3.0)), ("z", n(0.5))]);
    add(&mut doc, "PD_TOP", "Port", &[("system", r("SYS")), ("x", n(10.0)), ("y", n(3.0)), ("z", n(4.0))]);
    add(
        &mut doc,
        "RISER_RECT",
        "Segment",
        &[
            ("system", r("SYS")),
            ("from", r("PD_BOT")),
            ("to", r("PD_TOP")),
            ("shape", t("rect")),
            ("width", n(0.4)),
            ("height", n(0.3)),
        ],
    );

    // 5. Ramp penetrating S1 (length = 2.0, width = 1.0, z in [0, 3.0])
    add(
        &mut doc,
        "RAMP1",
        "Ramp",
        &[
            ("base", r("L0")),
            ("top", r("L1")),
            ("x", n(4.0)),
            ("y", n(5.5)),
            ("angle", n(0.0)),
            ("width", n(1.0)),
            ("length", n(2.0)),
        ],
    );

    // Flush Chimney against W_NORTH exterior face (W_NORTH y=8.0, t=0.3 -> left face at y=8.15;
    // chimney depth 0.6 centred at y=8.45 sits flush at y=8.15). Note W_NORTH runs +x so left is +y!
    add(
        &mut doc,
        "CH_FLUSH",
        "Chimney",
        &[
            ("level", r("L0")),
            ("height", n(3.5)),
            ("x", n(2.0)),
            ("y", n(8.45)),
            ("width", n(0.6)),
            ("depth", n(0.6)),
            ("flashing", Value::Bool(false)),
        ],
    );

    doc
}

#[test]
fn strict_three_stratum_dag_has_zero_cycles_and_respects_strata() {
    let _guard = BOOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let doc = full_auto_void_doc();
    let db = bim_incr::Db::new();
    db.set::<bim_model::query::EntitySet>(&(), Some(doc.entities().map(|e| e.id).collect()));
    db.set::<bim_model::query::ExtensionGeometries>(&(), Some(Default::default()));
    db.set::<bim_model::query::HasParametricInput>(&(), Some(false));
    db.set::<bim_model::query::GridAnchoredWallsInput>(&(), Some(std::sync::Arc::new(Vec::new())));
    for e in doc.entities() {
        db.set::<bim_model::query::Record>(&e.id, Some(e.clone()));
    }
    db.set::<bim_model::query::OpeningsOfInput>(&id("W_NORTH"), Some(vec![id("WIN_1")]));
    db.set::<bim_model::query::RoofPlanesOfInput>(&id("ROOF"), Some(vec![id("RP1")]));
    db.take_log();

    // Stratum 1: demand EVERY Stratum 1 footprint/parametric query.
    let _ = db.get::<ResolvedParams>(&());
    let _ = db.get::<WallOuterLeafFootprint>(&id("W_BASE"));
    let _ = db.get::<SlabRawFootprint>(&id("S1"));
    let _ = db.get::<RoofPlaneRawRegions2D>(&id("RP1"));
    let _ = db.get::<RoofPlaneRawFootprint>(&id("RP1"));
    let _ = db.get::<ChimneyFootprint>(&id("CH1"));
    let _ = db.get::<StairVoidFootprint>(&id("ST1"));
    let _ = db.get::<RampFootprint>(&id("RAMP1"));
    let _ = db.get::<MepRiserFootprint>(&id("RISER_ROUND"));
    let _ = db.get::<MepRiserFootprint>(&id("RISER_RECT"));
    let _ = db.get::<FoundationFootprint>(&id("FND_BASE"));
    let _ = db.get::<SiteTerrainSurface>(&id("SITE"));
    let log1 = db.take_log();
    assert!(!log1.is_empty());
    for e in &log1 {
        let s = stratum_of_query_name(e.query_name())
            .unwrap_or_else(|| panic!("unclassified query in Stratum 1 log: {}", e.query_name()));
        assert_eq!(s, 1, "Stratum 1 illegally executed Stratum {s} query: {}", e.query_name());
    }

    // Stratum 2: must execute ZERO Stratum 3 queries and ZERO polygon booleans.
    let bools_before = poly_bool_calls();
    let _ = db.get::<PenetratorIndex>(&());
    let _ = db.get::<SlabAutoVoids2D>(&id("S1"));
    let _ = db.get::<RoofPlaneAutoVoids2D>(&id("RP1"));
    let graph = db.get::<HostInterfaceGraphQuery>(&());
    let log2 = db.take_log();
    assert_eq!(poly_bool_calls(), bools_before, "Stratum 2 must run zero polygon booleans");
    for e in &log2 {
        let s = stratum_of_query_name(e.query_name())
            .unwrap_or_else(|| panic!("unclassified query in Stratum 2 log: {}", e.query_name()));
        assert!(s <= 2, "Stratum 2 illegally executed Stratum {s} query: {}", e.query_name());
    }
    assert!(graph.penetrates(id("CH1"), id("S1")));
    assert!(graph.penetrates(id("CH1"), id("RP1")));
    assert!(graph.penetrates(id("ST1"), id("S1")));
    assert!(graph.penetrates(id("RAMP1"), id("S1")));
    assert!(graph.penetrates(id("RISER_ROUND"), id("S1")));
    assert!(graph.penetrates(id("RISER_ROUND"), id("RP1")));
    assert!(graph.penetrates(id("RISER_RECT"), id("S1")));

    // Stratum 3: compile solids cleanly with zero cycles.
    for e in doc.entities() {
        let _ = db.get::<ElementSolid>(&e.id);
    }
    let _ = db.get::<WallLayers>(&id("W_BASE"));
    let _ = db.take_log();
}

#[test]
fn auto_voids_are_exact_watertight_without_manual_openings_and_clash_is_clean() {
    let _guard = BOOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let doc = full_auto_void_doc();
    assert!(doc.entities().all(|e| e.kind != "SlabOpening" && e.kind != "RoofOpening"));

    let model = Model::compile(&doc);
    let g = &model.host_interface_graph;

    // Verify HostInterfaceGraph edge kinds directly.
    let has_kind = |a: &str, b: &str, kind: InterfaceKind| {
        let (ia, ib) = (id(a).min(id(b)), id(a).max(id(b)));
        g.edges.iter().any(|e| e.a == ia && e.b == ib && e.kind == kind)
    };
    assert!(has_kind("WIN_1", "W_NORTH", InterfaceKind::OpeningHost));
    assert!(has_kind("CH1", "S1", InterfaceKind::Penetration));
    assert!(has_kind("CH1", "RP1", InterfaceKind::Penetration));
    assert!(has_kind("ST1", "S1", InterfaceKind::Penetration));
    assert!(has_kind("RAMP1", "S1", InterfaceKind::Penetration));
    assert!(has_kind("RISER_ROUND", "S1", InterfaceKind::Penetration));
    assert!(has_kind("RISER_ROUND", "RP1", InterfaceKind::Penetration));
    assert!(has_kind("RISER_RECT", "S1", InterfaceKind::Penetration));
    assert!(has_kind("CH_FLUSH", "W_NORTH", InterfaceKind::FlushContact));
    assert!(has_kind("FND_BASE", "SITE", InterfaceKind::SiteEarthContact));
    assert!(has_kind("W_BASE", "SITE", InterfaceKind::SiteEarthContact));

    // Verify exact subtracted Slab area & volume (zero manual SlabOpening entities).
    let s1_geom = model.slabs.iter().find(|s| s.name == "S1").unwrap();
    let s1_el = model.element(id("S1")).unwrap();
    assert!(s1_el.mesh.is_closed(), "S1 must be closed");
    assert!(s1_el.mesh.to_solid().is_closed_manifold(), "S1 must be 2-manifold");
    let raw_slab_area = 11.0 * 7.0;
    let void_area = 0.8 * 0.6 + 2.8 * 1.0 + 2.0 * 1.0 + a16(0.1) + 0.4 * 0.3;
    let want_area = raw_slab_area - void_area;
    assert!(
        (s1_geom.area - want_area).abs() < 1e-9,
        "S1 net area {} vs expected {want_area}",
        s1_geom.area
    );
    assert!(
        (s1_el.mesh.volume() - want_area * 0.2).abs() < 1e-9,
        "S1 mesh volume {} vs expected {}",
        s1_el.mesh.volume(),
        want_area * 0.2
    );

    // Verify exact subtracted RoofPlane area & volume (zero manual RoofOpening entities).
    let roof_geom = model.roofs.iter().find(|r| r.name == "ROOF").unwrap();
    let rp1_el = model.element(id("RP1")).unwrap();
    assert!(rp1_el.mesh.is_closed(), "RP1 must be closed");
    assert!(rp1_el.mesh.to_solid().is_closed_manifold(), "RP1 must be 2-manifold");
    let want_roof_plan = 11.0 * 7.0 - (0.8 * 0.6 + a16(0.1));
    assert!(
        (roof_geom.volume - want_roof_plan * 0.2).abs() < 1e-9,
        "ROOF volume {} vs expected {}",
        roof_geom.volume,
        want_roof_plan * 0.2
    );
    assert!(
        (rp1_el.mesh.volume() - want_roof_plan * 0.2).abs() < 1e-9,
        "RP1 mesh volume {} vs expected {}",
        rp1_el.mesh.volume(),
        want_roof_plan * 0.2
    );

    // Zero hard clashes across the whole model (auto-voids, flush chimney, embedded foundation & basement wall).
    let report = clash::clash(&doc, &model, 0.0);
    assert!(report.hard.is_empty(), "expected 0 hard clashes, got {:?}", report.hard);

    // Adding a duplicate manual SlabOpening matching CH1 must NOT double-subtract!
    let mut doc_dup = doc.clone();
    add(
        &mut doc_dup,
        "SO_DUP_CH1",
        "SlabOpening",
        &[("host", r("S1")), ("boundary", nl(&[1.6, 1.7, 2.4, 1.7, 2.4, 2.3, 1.6, 2.3]))],
    );
    let m_dup = Model::compile(&doc_dup);
    let s1_dup = m_dup.slabs.iter().find(|s| s.name == "S1").unwrap();
    assert!(
        (s1_dup.area - want_area).abs() < 1e-9,
        "duplicate SlabOpening must not double-subtract: {} vs {want_area}",
        s1_dup.area
    );
}

#[test]
fn genuine_foreign_collisions_are_still_reported_as_hard_clashes() {
    let mut doc = full_auto_void_doc();
    // 1. Horizontal pipe hitting window glass (WIN_1 on W_NORTH at x ∈ [5.0, 6.5], y=8.0, z ∈ [0.9, 2.3]).
    add(&mut doc, "PW0", "Port", &[("system", r("SYS")), ("x", n(5.75)), ("y", n(7.0)), ("z", n(1.5))]);
    add(&mut doc, "PW1", "Port", &[("system", r("SYS")), ("x", n(5.75)), ("y", n(9.0)), ("z", n(1.5))]);
    add(
        &mut doc,
        "PIPE_HIT_GLASS",
        "Segment",
        &[
            ("system", r("SYS")),
            ("from", r("PW0")),
            ("to", r("PW1")),
            ("shape", t("round")),
            ("diameter", n(0.1)),
        ],
    );

    // 2. Structural Beam intersecting vertical MEP riser RISER_RECT at (10.0, 3.0, 2.6).
    add(
        &mut doc,
        "BEAM_HIT",
        "Beam",
        &[
            ("level", r("L1")),
            ("x1", n(9.0)),
            ("y1", n(3.0)),
            ("x2", n(11.0)),
            ("y2", n(3.0)),
            ("section_b", n(0.3)),
            ("section_h", n(0.4)),
            ("z_offset", n(0.2)),
        ],
    );

    // 3. Horizontal pipe penetrating S1 slab edge (z=2.9) — NOT a vertical riser, MUST clash!
    add(&mut doc, "PS0", "Port", &[("system", r("SYS")), ("x", n(0.0)), ("y", n(6.0)), ("z", n(2.9))]);
    add(&mut doc, "PS1", "Port", &[("system", r("SYS")), ("x", n(2.0)), ("y", n(6.0)), ("z", n(2.9))]);
    add(
        &mut doc,
        "PIPE_HIT_SLAB",
        "Segment",
        &[
            ("system", r("SYS")),
            ("from", r("PS0")),
            ("to", r("PS1")),
            ("shape", t("round")),
            ("diameter", n(0.1)),
        ],
    );

    let session = Session::from_document(&doc);
    let model = session.model();
    let rep = clash::clash(&doc, &model, 0.0);
    let pairs: Vec<(&str, &str)> = rep.hard.iter().map(|c| (c.a.as_str(), c.b.as_str())).collect();
    assert!(pairs.contains(&("PIPE_HIT_GLASS", "WIN_1")), "expected glass clash: {pairs:?}");
    assert!(pairs.contains(&("BEAM_HIT", "RISER_RECT")), "expected beam-riser clash: {pairs:?}");
    assert!(pairs.contains(&("PIPE_HIT_SLAB", "S1")), "expected horizontal pipe-slab clash: {pairs:?}");
}

#[test]
fn column_slab_join_and_stair_railing_flush_contact() {
    let mut doc = full_auto_void_doc();
    // 1. Column terminating cleanly at S1 (L0 -> L1) -> ColumnSlabJoin, NOT a hard clash.
    add(
        &mut doc,
        "COL_SUP",
        "Column",
        &[
            ("x", n(5.0)),
            ("y", n(5.0)),
            ("base", r("L0")),
            ("top", r("L1")),
            ("section_b", n(0.25)),
            ("section_h", n(0.25)),
            ("material", r("MC")),
        ],
    );
    // 2. Mid-span column piercing right through S1 (L0 -> L2, neither end at L1) -> MUST still clash!
    add(
        &mut doc,
        "COL_PIERCE",
        "Column",
        &[
            ("x", n(7.0)),
            ("y", n(5.0)),
            ("base", r("L0")),
            ("top", r("L2")),
            ("section_b", n(0.25)),
            ("section_h", n(0.25)),
            ("material", r("MC")),
        ],
    );
    // 3. Railing hosted on ST1 (which penetrates S1) -> FlushContact with S1, NOT a hard clash.
    add(
        &mut doc,
        "RAIL_ST1",
        "Railing",
        &[
            ("stair", r("ST1")),
            ("side", t("right")),
            ("height", n(1.0)),
            ("post_spacing", n(1.1)),
            ("rail_radius", n(0.025)),
            ("material", r("MC")),
        ],
    );

    let session = Session::from_document(&doc);
    let model = session.model();
    let hig = &model.host_interface_graph;
    let id = |s: &str| EntityId::parse(s);

    assert!(
        hig.edges.iter().any(|e| e.kind == InterfaceKind::ColumnSlabJoin
            && e.a == id("COL_SUP").min(id("S1"))
            && e.b == id("COL_SUP").max(id("S1"))),
        "expected ColumnSlabJoin edge for COL_SUP–S1"
    );
    assert!(
        !hig.edges.iter().any(|e| e.kind == InterfaceKind::ColumnSlabJoin
            && e.a == id("COL_PIERCE").min(id("S1"))
            && e.b == id("COL_PIERCE").max(id("S1"))),
        "mid-span COL_PIERCE must NOT receive ColumnSlabJoin with S1"
    );
    assert!(
        hig.edges.iter().any(|e| e.kind == InterfaceKind::FlushContact
            && e.source == id("RAIL_ST1")
            && e.target == id("S1")),
        "expected FlushContact edge for RAIL_ST1 -> S1"
    );

    let rep = clash::clash(&doc, &model, 0.0);
    let pairs: Vec<(&str, &str)> = rep.hard.iter().map(|c| (c.a.as_str(), c.b.as_str())).collect();
    assert!(!pairs.contains(&("COL_SUP", "S1")), "COL_SUP–S1 should be excluded: {pairs:?}");
    assert!(!pairs.contains(&("RAIL_ST1", "S1")), "RAIL_ST1–S1 should be excluded: {pairs:?}");
    assert!(pairs.contains(&("COL_PIERCE", "S1")), "mid-span COL_PIERCE–S1 must still clash: {pairs:?}");
}

