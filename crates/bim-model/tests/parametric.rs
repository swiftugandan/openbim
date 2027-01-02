use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

use bim_doc::{Document, EntityId, Op, Value};
use bim_model::parametric::solve_document;
use bim_model::{Mesh, Model, Session};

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

fn base_wall_type(doc: &mut Document) {
    add(doc, "M_CONC", "Material", &[("name", t("concrete")), ("conductivity", n(1.4))]);
    add(
        doc,
        "WT",
        "WallType",
        &[
            ("layer_thickness", nl(&[0.20])),
            ("layer_material", Value::List(vec![r("M_CONC")])),
            ("layer_role", Value::List(vec![t("core")])),
        ],
    );
}

fn bbox(m: &Mesh) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in &m.positions {
        lo[0] = lo[0].min(p.x);
        lo[1] = lo[1].min(p.y);
        lo[2] = lo[2].min(p.z);
        hi[0] = hi[0].max(p.x);
        hi[1] = hi[1].max(p.y);
        hi[2] = hi[2].max(p.z);
    }
    (lo, hi)
}

fn assert_close(a: f64, b: f64, tol: f64, label: &str) {
    assert!((a - b).abs() < tol, "{label}: got {a}, expected {b} (diff {})", (a - b).abs());
}

#[test]
fn grid_shift_pulls_grid_anchored_walls_and_align_grid_walls_and_columns() {
    let mut doc = Document::new();
    base_wall_type(&mut doc);
    add(&mut doc, "L1", "Level", &[("elevation", n(0.0))]);
    add(&mut doc, "L2", "Level", &[("elevation", n(3.0))]);
    add(&mut doc, "GA", "Grid", &[("label", t("A")), ("x1", n(0.0)), ("y1", n(-2.0)), ("x2", n(0.0)), ("y2", n(10.0))]);
    add(&mut doc, "GB", "Grid", &[("label", t("B")), ("x1", n(6.0)), ("y1", n(-2.0)), ("x2", n(6.0)), ("y2", n(10.0))]);

    // Horizontal wall anchored by grid_a/grid_b endpoint refs.
    add(
        &mut doc,
        "W_SPAN",
        "Wall",
        &[
            ("level", r("L1")),
            ("type", r("WT")),
            ("x1", n(0.0)),
            ("y1", n(0.0)),
            ("x2", n(6.0)),
            ("y2", n(0.0)),
            ("height", n(2.8)),
            ("grid_a", r("GA")),
            ("grid_b", r("GB")),
        ],
    );
    // Vertical wall aligned along GA.
    add(
        &mut doc,
        "W_ALIGN",
        "Wall",
        &[
            ("level", r("L1")),
            ("type", r("WT")),
            ("x1", n(0.0)),
            ("y1", n(1.0)),
            ("x2", n(0.0)),
            ("y2", n(5.0)),
            ("height", n(2.8)),
        ],
    );
    add(&mut doc, "C_ALIGN_W", "Constraint", &[("kind", t("align_grid")), ("a", r("W_ALIGN")), ("b", r("GA"))]);

    // Column aligned along GA.
    add(
        &mut doc,
        "COL",
        "Column",
        &[
            ("x", n(0.0)),
            ("y", n(6.0)),
            ("base", r("L1")),
            ("top", r("L2")),
            ("section_b", n(0.4)),
            ("section_h", n(0.4)),
            ("material", r("M_CONC")),
        ],
    );
    add(&mut doc, "C_ALIGN_COL", "Constraint", &[("kind", t("align_grid")), ("a", r("COL")), ("b", r("GA"))]);

    // Unrelated wall on GB must not be invalidated when GA moves.
    add(
        &mut doc,
        "W_OTHER",
        "Wall",
        &[
            ("level", r("L1")),
            ("type", r("WT")),
            ("x1", n(6.0)),
            ("y1", n(1.0)),
            ("x2", n(6.0)),
            ("y2", n(5.0)),
            ("height", n(2.8)),
        ],
    );
    add(&mut doc, "C_OTHER", "Constraint", &[("kind", t("align_grid")), ("a", r("W_OTHER")), ("b", r("GB"))]);

    let mut session = Session::from_document(&doc);
    assert!(session.conflicts().is_empty(), "unexpected conflicts: {:?}", session.conflicts());

    let stats = session.apply(vec![
        Op::Set { id: id("GA"), key: "x1".into(), value: n(1.5) },
        Op::Set { id: id("GA"), key: "x2".into(), value: n(1.5) },
    ]);
    assert!(session.conflicts().is_empty(), "unexpected conflicts after shift: {:?}", session.conflicts());
    assert!(!stats.solids.contains(&"W_OTHER".to_string()), "unrelated wall should cut off: {:?}", stats.solids);

    // Authored props remain untouched.
    assert_eq!(session.document().get(id("W_SPAN")).unwrap().props.get("x1"), Some(&n(0.0)));
    assert_eq!(session.document().get(id("COL")).unwrap().props.get("x"), Some(&n(0.0)));

    let (span_lo, span_hi) = bbox(session.mesh("W_SPAN").unwrap());
    assert_close(span_lo[0], 1.5, 1e-6, "W_SPAN min x");
    assert_close(span_hi[0], 6.0, 1e-6, "W_SPAN max x");

    let (align_lo, align_hi) = bbox(session.mesh("W_ALIGN").unwrap());
    assert_close(0.5 * (align_lo[0] + align_hi[0]), 1.5, 1e-6, "W_ALIGN center x");

    let (col_lo, col_hi) = bbox(session.mesh("COL").unwrap());
    assert_close(0.5 * (col_lo[0] + col_hi[0]), 1.5, 1e-6, "COL center x");

    let (other_lo, other_hi) = bbox(session.mesh("W_OTHER").unwrap());
    assert_close(0.5 * (other_lo[0] + other_hi[0]), 6.0, 1e-6, "W_OTHER center x");
}

#[test]
fn datum_shifts_coupled_levels_stairs_and_roofs() {
    let mut doc = Document::new();
    base_wall_type(&mut doc);
    add(&mut doc, "L0", "Level", &[("elevation", n(0.0))]);
    add(&mut doc, "L1", "Level", &[("elevation", n(2.5))]); // overridden by datum to 3.2
    add(&mut doc, "L2", "Level", &[("elevation", n(5.0))]); // overridden by chained datum to 6.0

    add(&mut doc, "D01", "Constraint", &[("kind", t("datum")), ("a", r("L0")), ("b", r("L1")), ("value", n(3.2))]);
    add(&mut doc, "D12", "Constraint", &[("kind", t("datum")), ("a", r("L1")), ("b", r("L2")), ("value", n(2.8))]);

    add(&mut doc, "ST", "Stair", &[("base", r("L0")), ("top", r("L1"))]);
    add(
        &mut doc,
        "FL1",
        "StairFlight",
        &[
            ("stair", r("ST")),
            ("x", n(0.0)),
            ("y", n(0.0)),
            ("angle", n(0.0)),
            ("width", n(1.0)),
            ("riser_count", n(16.0)),
            ("tread", n(0.28)),
        ],
    );
    add(
        &mut doc,
        "LD1",
        "StairLanding",
        &[
            ("stair", r("ST")),
            ("boundary", nl(&[2.0, -0.5, 3.2, -0.5, 3.2, 0.5, 2.0, 0.5])),
            ("elevation", n(1.0)),
            ("thickness", n(0.15)),
        ],
    );
    add(&mut doc, "D_LD", "Constraint", &[("kind", t("datum")), ("a", r("L0")), ("b", r("LD1")), ("value", n(1.6))]);

    add(&mut doc, "RF", "Roof", &[("level", r("L2")), ("fascia_depth", n(0.0)), ("soffit_width", n(0.0)), ("gutter", Value::Bool(false))]);
    add(
        &mut doc,
        "RP",
        "RoofPlane",
        &[
            ("roof", r("RF")),
            ("boundary", nl(&[0.0, 0.0, 6.0, 0.0, 6.0, 4.0, 0.0, 4.0])),
            ("slope", n(0.25)),
            ("angle", n(FRAC_PI_2)),
            ("thickness", n(0.2)),
        ],
    );

    let mut session = Session::from_document(&doc);
    assert!(session.conflicts().is_empty(), "{:?}", session.conflicts());
    let m0 = session.model();
    assert_close(m0.resolved_num(id("L1"), "elevation").unwrap(), 3.2, 1e-9, "L1 initial");
    assert_close(m0.resolved_num(id("L2"), "elevation").unwrap(), 6.0, 1e-9, "L2 initial");
    assert_close(m0.stairs[0].riser, 0.2, 1e-9, "stair riser");
    assert_close(bbox(session.mesh("LD1").unwrap()).1[2], 1.6, 1e-9, "landing top initial");
    assert_close(bbox(session.mesh("RP").unwrap()).0[2], 6.0, 1e-6, "roof base initial");

    // Shift L0 by +1.25 m -> L1=4.45, L2=7.25, LD1=2.85, FL1 base=1.25, RP base=7.25.
    session.apply(vec![Op::Set { id: id("L0"), key: "elevation".into(), value: n(1.25) }]);
    assert!(session.conflicts().is_empty(), "{:?}", session.conflicts());
    let m1 = session.model();
    assert_close(m1.resolved_num(id("L1"), "elevation").unwrap(), 4.45, 1e-9, "L1 shifted");
    assert_close(m1.resolved_num(id("L2"), "elevation").unwrap(), 7.25, 1e-9, "L2 shifted");
    assert_close(m1.stairs[0].riser, 0.2, 1e-9, "stair riser preserved");
    assert_close(bbox(session.mesh("FL1").unwrap()).1[2], 4.45, 1e-6, "flight top shifted");
    assert_close(bbox(session.mesh("LD1").unwrap()).1[2], 2.85, 1e-6, "landing top shifted");
    assert_close(bbox(session.mesh("RP").unwrap()).0[2], 7.25, 1e-6, "roof base shifted");
}

#[test]
fn geometric_constraints_converge_within_1e6() {
    // 1. Coincident + distance on 2D Points
    let mut doc = Document::new();
    add(&mut doc, "P1", "Point", &[("x", n(0.0)), ("y", n(0.0))]);
    add(&mut doc, "P2", "Point", &[("x", n(2.5)), ("y", n(0.4))]);
    add(&mut doc, "P3", "Point", &[("x", n(2.9)), ("y", n(0.1))]);
    add(&mut doc, "C_DIST", "Constraint", &[("kind", t("distance")), ("a", r("P1")), ("b", r("P2")), ("value", n(4.0))]);
    add(&mut doc, "C_COIN", "Constraint", &[("kind", t("coincident")), ("a", r("P2")), ("b", r("P3"))]);
    let res = solve_document(&doc);
    assert!(res.conflicts.is_empty(), "{:?}", res.conflicts);
    let p1 = (res.get(id("P1"), "x").unwrap(), res.get(id("P1"), "y").unwrap());
    let p2 = (res.get(id("P2"), "x").unwrap(), res.get(id("P2"), "y").unwrap());
    let p3 = (res.get(id("P3"), "x").unwrap(), res.get(id("P3"), "y").unwrap());
    assert_close((p2.0 - p1.0).hypot(p2.1 - p1.1), 4.0, 1e-6, "distance P1-P2");
    assert_close((p3.0 - p2.0).hypot(p3.1 - p2.1), 0.0, 1e-6, "coincident P2-P3");

    // 2. Parallel, perpendicular, and angle on Walls relative to fixed Grids
    let mut wdoc = Document::new();
    add(&mut wdoc, "GX", "Grid", &[("label", t("X")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(5.0)), ("y2", n(0.0))]);
    add(&mut wdoc, "W_PAR", "Wall", &[("x1", n(0.0)), ("y1", n(2.0)), ("x2", n(4.0)), ("y2", n(2.7)), ("height", n(3.0))]);
    add(&mut wdoc, "W_PERP", "Wall", &[("x1", n(6.0)), ("y1", n(0.0)), ("x2", n(6.6)), ("y2", n(4.0)), ("height", n(3.0))]);
    add(&mut wdoc, "W_ANG", "Wall", &[("x1", n(10.0)), ("y1", n(0.0)), ("x2", n(13.0)), ("y2", n(2.5)), ("height", n(3.0))]);
    add(&mut wdoc, "CPAR", "Constraint", &[("kind", t("parallel")), ("a", r("GX")), ("b", r("W_PAR"))]);
    add(&mut wdoc, "CPERP", "Constraint", &[("kind", t("perpendicular")), ("a", r("GX")), ("b", r("W_PERP"))]);
    add(&mut wdoc, "CANG", "Constraint", &[("kind", t("angle")), ("a", r("GX")), ("b", r("W_ANG")), ("value", n(FRAC_PI_4))]);
    let wres = solve_document(&wdoc);
    assert!(wres.conflicts.is_empty(), "{:?}", wres.conflicts);

    let dir = |name: &str| {
        let x1 = wres.get(id(name), "x1").unwrap();
        let y1 = wres.get(id(name), "y1").unwrap();
        let x2 = wres.get(id(name), "x2").unwrap();
        let y2 = wres.get(id(name), "y2").unwrap();
        let dx = x2 - x1;
        let dy = y2 - y1;
        let l = dx.hypot(dy);
        (dx / l, dy / l)
    };
    let u_par = dir("W_PAR");
    assert_close(u_par.1, 0.0, 1e-6, "parallel sin");
    let u_perp = dir("W_PERP");
    assert_close(u_perp.0, 0.0, 1e-6, "perpendicular cos");
    let u_ang = dir("W_ANG");
    assert_close(u_ang.1.atan2(u_ang.0), FRAC_PI_4, 1e-6, "angle pi/4");

    // 3. 3D Point distance via Sketch3
    let mut doc3 = Document::new();
    add(&mut doc3, "Q1", "Point", &[("x", n(0.0)), ("y", n(0.0)), ("z", n(0.0))]);
    add(&mut doc3, "Q2", "Point", &[("x", n(1.0)), ("y", n(2.0)), ("z", n(2.0))]);
    add(&mut doc3, "CD3", "Constraint", &[("kind", t("distance")), ("a", r("Q1")), ("b", r("Q2")), ("value", n(5.0))]);
    let r3 = solve_document(&doc3);
    assert!(r3.conflicts.is_empty(), "{:?}", r3.conflicts);
    let q1 = [r3.get(id("Q1"), "x").unwrap(), r3.get(id("Q1"), "y").unwrap(), r3.get(id("Q1"), "z").unwrap()];
    let q2 = [r3.get(id("Q2"), "x").unwrap(), r3.get(id("Q2"), "y").unwrap(), r3.get(id("Q2"), "z").unwrap()];
    let d3 = ((q2[0] - q1[0]).powi(2) + (q2[1] - q1[1]).powi(2) + (q2[2] - q1[2]).powi(2)).sqrt();
    assert_close(d3, 5.0, 1e-6, "3D distance Q1-Q2");
}

#[test]
fn symbolic_expr_constraints_converge_accurately() {
    let mut doc = Document::new();
    add(&mut doc, "L1", "Level", &[("elevation", n(0.5))]);
    add(&mut doc, "L2", "Level", &[("elevation", n(2.0))]);
    add(&mut doc, "CE1", "Constraint", &[("kind", t("expr")), ("a", r("L1")), ("b", r("L2")), ("expr", t("b.elevation = a.elevation + 3.2"))]);

    add(&mut doc, "P1", "Point", &[("x", n(0.0)), ("y", n(0.0))]);
    add(&mut doc, "P2", "Point", &[("x", n(3.0)), ("y", n(0.0))]);
    add(&mut doc, "CE2", "Constraint", &[("kind", t("expr")), ("a", r("P1")), ("b", r("P2")), ("expr", t("distance(a,b) = 4.0"))]);

    let mut session = Session::from_document(&doc);
    assert!(session.conflicts().is_empty(), "{:?}", session.conflicts());
    assert_close(session.resolved_params().get(id("L2"), "elevation").unwrap(), 3.7, 1e-9, "expr L2");
    let p1 = (session.resolved_params().get(id("P1"), "x").unwrap(), session.resolved_params().get(id("P1"), "y").unwrap());
    let p2 = (session.resolved_params().get(id("P2"), "x").unwrap(), session.resolved_params().get(id("P2"), "y").unwrap());
    assert_close((p2.0 - p1.0).hypot(p2.1 - p1.1), 4.0, 1e-9, "expr distance(a,b)");

    // Shifting L1 updates L2 automatically via symbolic expr.
    session.apply(vec![Op::Set { id: id("L1"), key: "elevation".into(), value: n(2.0) }]);
    assert_close(session.resolved_params().get(id("L2"), "elevation").unwrap(), 5.2, 1e-9, "expr L2 after L1 shift");
}

#[test]
fn conflicting_constraints_emit_diagnostics_without_corrupting_valid_groups() {
    let mut doc = Document::new();
    base_wall_type(&mut doc);
    add(&mut doc, "L0", "Level", &[("elevation", n(0.0))]);
    add(&mut doc, "L_GOOD", "Level", &[("elevation", n(2.0))]);
    add(&mut doc, "L_BAD", "Level", &[("elevation", n(1.5))]);

    // Valid datum group: L_GOOD must move to 3.2.
    add(&mut doc, "D_GOOD", "Constraint", &[("kind", t("datum")), ("a", r("L0")), ("b", r("L_GOOD")), ("value", n(3.2))]);
    // Conflicting datum group sharing fixed driver L0: must NOT poison L_GOOD, must leave L_BAD at 1.5.
    add(&mut doc, "D_BAD1", "Constraint", &[("kind", t("datum")), ("a", r("L0")), ("b", r("L_BAD")), ("value", n(3.0))]);
    add(&mut doc, "D_BAD2", "Constraint", &[("kind", t("datum")), ("a", r("L0")), ("b", r("L_BAD")), ("value", n(5.0))]);

    // Conflicting wall distance constraints + invalid expr syntax.
    add(&mut doc, "P1", "Point", &[("x", n(0.0)), ("y", n(0.0))]);
    add(&mut doc, "P2", "Point", &[("x", n(2.0)), ("y", n(0.0))]);
    add(&mut doc, "CD_BAD1", "Constraint", &[("kind", t("distance")), ("a", r("P1")), ("b", r("P2")), ("value", n(3.0))]);
    add(&mut doc, "CD_BAD2", "Constraint", &[("kind", t("distance")), ("a", r("P1")), ("b", r("P2")), ("value", n(6.0))]);
    add(&mut doc, "CE_SYNTAX", "Constraint", &[("kind", t("expr")), ("a", r("L0")), ("expr", t("bad = = 1"))]);

    // Valid wall hosted on L_GOOD must reflect 3.2 m base elevation cleanly.
    add(
        &mut doc,
        "W_GOOD",
        "Wall",
        &[
            ("level", r("L_GOOD")),
            ("type", r("WT")),
            ("x1", n(0.0)),
            ("y1", n(0.0)),
            ("x2", n(4.0)),
            ("y2", n(0.0)),
            ("height", n(2.8)),
        ],
    );

    let session = Session::from_document(&doc);
    let model = session.model();
    assert_eq!(model.conflicts, session.conflicts());
    let reasons: Vec<(&str, &str)> = model.conflicts.iter().map(|c| (c.entity_name.as_str(), c.reason.as_str())).collect();
    for expected in [
        ("D_BAD1", "constraint_unsatisfiable"),
        ("D_BAD2", "constraint_unsatisfiable"),
        ("CD_BAD1", "constraint_unsatisfiable"),
        ("CD_BAD2", "constraint_unsatisfiable"),
        ("CE_SYNTAX", "constraint_invalid_expr"),
    ] {
        assert!(reasons.contains(&expected), "missing conflict {expected:?} in {reasons:?}");
    }
    assert!(!reasons.iter().any(|&(e, _)| e == "D_GOOD"), "valid D_GOOD must not conflict: {reasons:?}");

    // Valid group stays solved; conflicting groups fall back cleanly to authored values.
    assert_close(model.resolved_num(id("L_GOOD"), "elevation").unwrap(), 3.2, 1e-9, "L_GOOD solved");
    assert_eq!(model.resolved_num(id("L_BAD"), "elevation"), None, "L_BAD must fall back to authored");
    assert_eq!(model.resolved_num(id("P2"), "x"), None, "P2 must fall back to authored");
    assert_close(bbox(session.mesh("W_GOOD").unwrap()).0[2], 3.2, 1e-6, "W_GOOD base z");

    // Fresh Model::compile matches Session deterministically.
    let fresh = Model::compile(&doc);
    assert_eq!(fresh.conflicts, model.conflicts);
    assert_eq!(fresh.resolved_params, model.resolved_params);
}
