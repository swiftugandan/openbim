use std::sync::{Arc, Mutex};

use bim_doc::{Document, EntityId, Op, Value};
use bim_model::query::{
    RoofPlaneRegions2D, SlabBaseMesh, SlabCutRegions, SlabPlan2D, WallBaseSolid, WallOuterLeaf2D,
    WallPlan2D,
};
use bim_model::{poly_bool_calls, Model, Session};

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
    doc.apply(Op::Set { id: eid, key: "_schema".to_string(), value: n(f64::from(Document::SCHEMA_VERSION)) }).unwrap();
    for (k, v) in props {
        doc.apply(Op::Set { id: eid, key: (*k).to_string(), value: v.clone() }).unwrap();
    }
}

fn assert_models_bit_equal(a: &Model, b: &Model) {
    assert_eq!(a.materials, b.materials, "materials mismatch");
    assert_eq!(a.walls, b.walls, "walls mismatch");
    assert_eq!(a.slabs, b.slabs, "slabs mismatch");
    assert_eq!(a.curtain_walls, b.curtain_walls, "curtain_walls mismatch");
    assert_eq!(a.stairs, b.stairs, "stairs mismatch");
    assert_eq!(a.roofs, b.roofs, "roofs mismatch");
    assert_eq!(a.diagnostics, b.diagnostics, "diagnostics mismatch");
    assert_eq!(a.elements.len(), b.elements.len(), "element count mismatch");
    for (ea, eb) in a.elements.iter().zip(&b.elements) {
        assert_eq!(ea.id, eb.id, "element id mismatch");
        assert_eq!(ea.name, eb.name, "element name mismatch");
        assert_eq!(ea.kind, eb.kind, "element kind mismatch");
        assert_eq!(ea.mesh.triangles, eb.mesh.triangles, "triangles mismatch on {}", ea.name);
        assert_eq!(ea.mesh.material_ids, eb.mesh.material_ids, "material_ids mismatch on {}", ea.name);
        assert_eq!(ea.mesh.parts, eb.mesh.parts, "parts mismatch on {}", ea.name);
        assert_eq!(ea.mesh.positions.len(), eb.mesh.positions.len(), "position count mismatch on {}", ea.name);
        for (i, (pa, pb)) in ea.mesh.positions.iter().zip(&eb.mesh.positions).enumerate() {
            assert_eq!(
                (pa.x.to_bits(), pa.y.to_bits(), pa.z.to_bits()),
                (pb.x.to_bits(), pb.y.to_bits(), pb.z.to_bits()),
                "vertex {i} mismatch on {}: {pa:?} vs {pb:?}",
                ea.name
            );
        }
    }
}

fn fnv1a_model_hash(model: &Model) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for e in &model.elements {
        mix(e.name.as_bytes());
        mix(e.kind.as_bytes());
        mix(&e.id.0.to_le_bytes());
        for p in &e.mesh.positions {
            mix(&p.x.to_bits().to_le_bytes());
            mix(&p.y.to_bits().to_le_bytes());
            mix(&p.z.to_bits().to_le_bytes());
        }
        for tri in &e.mesh.triangles {
            for &idx in tri {
                mix(&idx.to_le_bytes());
            }
        }
        for &mid in &e.mesh.material_ids {
            mix(&mid.to_le_bytes());
        }
    }
    h
}

fn zshift_fixture() -> Document {
    let mut doc = Document::new();
    add(&mut doc, "L1", "Level", &[("elevation", n(0.0))]);
    add(&mut doc, "L2", "Level", &[("elevation", n(3.5))]);
    add(&mut doc, "L3", "Level", &[("elevation", n(7.0))]);
    add(&mut doc, "M_CONC", "Material", &[("name", t("concrete")), ("conductivity", n(1.4))]);
    add(&mut doc, "M_BRICK", "Material", &[("name", t("brick")), ("conductivity", n(0.7))]);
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
    // Floor 1 walls (with L-join and T-join + door & window openings)
    add(&mut doc, "W1_A", "Wall", &[("level", r("L1")), ("type", r("WT_EXT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(0.0)), ("height", n(3.3))]);
    add(&mut doc, "W1_B", "Wall", &[("level", r("L1")), ("type", r("WT_EXT")), ("x1", n(8.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(6.0)), ("height", n(3.3))]);
    add(&mut doc, "W1_T", "Wall", &[("level", r("L1")), ("type", r("WT_EXT")), ("x1", n(4.0)), ("y1", n(0.0)), ("x2", n(4.0)), ("y2", n(4.0)), ("height", n(3.3))]);
    add(&mut doc, "D1", "Opening", &[("host", r("W1_A")), ("kind", t("door")), ("offset", n(1.5)), ("sill", n(0.0)), ("width", n(1.0)), ("height", n(2.1))]);
    add(&mut doc, "WN1", "Opening", &[("host", r("W1_B")), ("kind", t("window")), ("offset", n(2.0)), ("sill", n(0.9)), ("width", n(1.5)), ("height", n(1.4))]);

    // Floor 2 walls & slab with overlapping SlabOpenings (exercises non-convex boolean arrangement)
    add(&mut doc, "W2_A", "Wall", &[("level", r("L2")), ("type", r("WT_EXT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(0.0)), ("height", n(3.3))]);
    add(&mut doc, "W2_B", "Wall", &[("level", r("L2")), ("type", r("WT_EXT")), ("x1", n(8.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(6.0)), ("height", n(3.3))]);
    add(&mut doc, "D2", "Opening", &[("host", r("W2_A")), ("kind", t("door")), ("offset", n(2.0)), ("sill", n(0.0)), ("width", n(0.9)), ("height", n(2.1))]);
    add(&mut doc, "WN2", "Opening", &[("host", r("W2_B")), ("kind", t("window")), ("offset", n(1.5)), ("sill", n(0.9)), ("width", n(1.6)), ("height", n(1.4))]);
    add(
        &mut doc,
        "S2",
        "Slab",
        &[
            ("level", r("L2")),
            ("thickness", n(0.20)),
            ("boundary", nl(&[0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0])),
        ],
    );
    add(
        &mut doc,
        "SO2_A",
        "SlabOpening",
        &[
            ("host", r("S2")),
            ("boundary", nl(&[1.0, 1.0, 3.0, 1.0, 3.0, 3.0, 1.0, 3.0])),
        ],
    );
    add(
        &mut doc,
        "SO2_B",
        "SlabOpening",
        &[
            ("host", r("S2")),
            ("boundary", nl(&[2.0, 1.0, 4.0, 1.0, 4.0, 3.0, 2.0, 3.0])),
        ],
    );
    add(&mut doc, "C1", "Column", &[("x", n(0.5)), ("y", n(5.5)), ("base", r("L1")), ("top", r("L2")), ("section_b", n(0.3)), ("section_h", n(0.3))]);
    add(&mut doc, "B2", "Beam", &[("level", r("L2")), ("x1", n(0.0)), ("y1", n(6.0)), ("x2", n(8.0)), ("y2", n(6.0)), ("section_b", n(0.25)), ("section_h", n(0.4)), ("z_offset", n(0.2))]);

    // Level 3 roof with skylight RoofOpening (exercises roof polygon subtraction)
    add(&mut doc, "R3", "Roof", &[("level", r("L3")), ("fascia_depth", n(0.0)), ("soffit_width", n(0.0)), ("gutter", Value::Bool(false))]);
    add(
        &mut doc,
        "RP3_A",
        "RoofPlane",
        &[
            ("roof", r("R3")),
            ("boundary", nl(&[0.0, 0.0, 8.0, 0.0, 8.0, 3.0, 0.0, 3.0])),
            ("slope", n(0.3)),
            ("angle", n(std::f64::consts::FRAC_PI_2)),
            ("thickness", n(0.2)),
        ],
    );
    add(
        &mut doc,
        "RP3_B",
        "RoofPlane",
        &[
            ("roof", r("R3")),
            ("boundary", nl(&[0.0, 6.0, 8.0, 6.0, 8.0, 3.0, 0.0, 3.0])),
            ("slope", n(0.3)),
            ("angle", n(-std::f64::consts::FRAC_PI_2)),
            ("thickness", n(0.2)),
        ],
    );
    add(
        &mut doc,
        "RO3",
        "RoofOpening",
        &[
            ("host", r("RP3_A")),
            ("boundary", nl(&[2.0, 0.8, 3.2, 0.8, 3.2, 1.8, 2.0, 1.8])),
        ],
    );
    doc
}

#[test]
fn rigid_level_elevation_shift_skips_booleans_and_matches_fresh_build() {
    let _guard = BOOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = zshift_fixture();

    let bools_start = poly_bool_calls();
    let mut session = Session::from_document(&doc);
    assert!(
        poly_bool_calls() > bools_start,
        "fixture must execute polygon booleans on initial build"
    );

    // 1. Shift L2 and L3 rigidly upward by +0.65 m (no 2D topology change; columns on L1 adjust height).
    let bools_before = poly_bool_calls();
    session.db().take_log();
    let ops = vec![
        Op::Set { id: id("L2"), key: "elevation".to_string(), value: n(4.15) },
        Op::Set { id: id("L3"), key: "elevation".to_string(), value: n(7.65) },
    ];
    for op in &ops {
        doc.apply(op.clone()).unwrap();
    }
    let stats = session.apply(ops);
    let log = session.db().take_log();
    let shifted_ids: std::collections::BTreeSet<EntityId> =
        stats.rigid_z_shifts.iter().map(|&(eid, _)| eid).collect();
    for expected in ["W2_A", "W2_B", "S2", "B2", "RP3_A", "RP3_B"] {
        assert!(shifted_ids.contains(&id(expected)), "missing rigid_z_shift for {expected}: {:?}", stats.rigid_z_shifts);
    }
    assert!(!shifted_ids.contains(&id("C1")), "height-changing column C1 must not be a rigid Z-shift");
    for &(_, dz) in &stats.rigid_z_shifts {
        assert!((dz - 0.65).abs() < 1e-12, "unexpected dz: {dz}");
    }
    let bools_after = poly_bool_calls();
    assert_eq!(bools_after, bools_before, "rigid Z-shift must run zero polygon booleans");
    for e in &log {
        assert!(!e.is::<SlabPlan2D>(), "unexpected SlabPlan2D recompute: {e:?}");
        assert!(!e.is::<SlabCutRegions>(), "unexpected SlabCutRegions recompute: {e:?}");
        assert!(!e.is::<SlabBaseMesh>(), "unexpected SlabBaseMesh recompute: {e:?}");
        assert!(!e.is::<WallPlan2D>(), "unexpected WallPlan2D recompute: {e:?}");
        assert!(!e.is::<WallOuterLeaf2D>(), "unexpected WallOuterLeaf2D recompute: {e:?}");
        assert!(!e.is::<WallBaseSolid>(), "unexpected WallBaseSolid recompute: {e:?}");
        assert!(!e.is::<RoofPlaneRegions2D>(), "unexpected RoofPlaneRegions2D recompute: {e:?}");
    }
    let fresh = Model::compile(&doc);
    assert_models_bit_equal(&session.model(), &fresh);

    // 2. Shift L3 alone upward by +0.40 m (roof + skylight): zero booleans, exact bit equality.
    let bools_before_r = poly_bool_calls();
    session.db().take_log();
    let op = Op::Set { id: id("L3"), key: "elevation".to_string(), value: n(8.05) };
    doc.apply(op.clone()).unwrap();
    session.apply(vec![op]);
    let log_r = session.db().take_log();
    assert_eq!(poly_bool_calls(), bools_before_r, "roof rigid Z-shift must run zero polygon booleans");
    assert!(
        log_r.iter().all(|e| !e.is::<RoofPlaneRegions2D>()),
        "RoofPlaneRegions2D must not re-run on rigid Level.elevation edit"
    );
    assert_models_bit_equal(&session.model(), &Model::compile(&doc));

    // 3. Verify non-rigid 2D opening edit DOES recompute booleans.
    let bools_before_edit = poly_bool_calls();
    let op = Op::Set {
        id: id("SO2_A"),
        key: "boundary".to_string(),
        value: nl(&[1.0, 1.0, 3.2, 1.0, 3.2, 3.0, 1.0, 3.0]),
    };
    doc.apply(op.clone()).unwrap();
    session.apply(vec![op]);
    assert!(poly_bool_calls() > bools_before_edit, "non-rigid SlabOpening edit must re-run booleans");
    assert_models_bit_equal(&session.model(), &Model::compile(&doc));
}

#[test]
fn deterministic_compile_hash_matches_across_runs() {
    let _guard = BOOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = Document::new();
    add(&mut doc, "M_CONC", "Material", &[("name", t("concrete")), ("conductivity", n(1.4))]);
    add(
        &mut doc,
        "WT",
        "WallType",
        &[
            ("layer_thickness", nl(&[0.20])),
            ("layer_material", Value::List(vec![r("M_CONC")])),
            ("layer_role", Value::List(vec![t("core")])),
        ],
    );
    for f in 0..=4 {
        add(&mut doc, &format!("L{f}"), "Level", &[("elevation", n((f as f64) * 3.5))]);
    }
    let mut m = 0usize;
    for f in 0..4 {
        let lvl = format!("L{f}");
        let top = format!("L{}", f + 1);
        for by in 0..3 {
            for bx in 0..3 {
                let ox = (bx as f64) * 6.0;
                let oy = (by as f64) * 5.0;
                let wx = format!("wx_{m}");
                add(&mut doc, &wx, "Wall", &[("level", r(&lvl)), ("type", r("WT")), ("x1", n(ox)), ("y1", n(oy)), ("x2", n(ox + 6.0)), ("y2", n(oy)), ("height", n(3.3))]);
                add(&mut doc, &format!("od_{m}"), "Opening", &[("host", r(&wx)), ("kind", t("door")), ("offset", n(2.0)), ("sill", n(0.0)), ("width", n(1.0)), ("height", n(2.1))]);
                add(&mut doc, &format!("wy_{m}"), "Wall", &[("level", r(&lvl)), ("type", r("WT")), ("x1", n(ox)), ("y1", n(oy)), ("x2", n(ox)), ("y2", n(oy + 5.0)), ("height", n(3.3))]);
                add(&mut doc, &format!("s_{m}"), "Slab", &[("level", r(&lvl)), ("thickness", n(0.20)), ("boundary", nl(&[ox, oy, ox + 6.0, oy, ox + 6.0, oy + 5.0, ox, oy + 5.0]))]);
                add(&mut doc, &format!("c_{m}"), "Column", &[("x", n(ox + 0.3)), ("y", n(oy + 0.3)), ("base", r(&lvl)), ("top", r(&top)), ("section_b", n(0.3)), ("section_h", n(0.3))]);
                add(&mut doc, &format!("b_{m}"), "Beam", &[("level", r(&top)), ("x1", n(ox)), ("y1", n(oy)), ("x2", n(ox + 6.0)), ("y2", n(oy)), ("section_b", n(0.3)), ("section_h", n(0.4)), ("z_offset", n(0.2))]);
                m += 1;
            }
        }
    }

    let first_model = Session::from_document(&doc).model();
    let first_hash = fnv1a_model_hash(&first_model);
    for _ in 0..3 {
        let again = Session::from_document(&doc).model();
        assert_eq!(fnv1a_model_hash(&again), first_hash);
        assert_models_bit_equal(&first_model, &again);
    }
    println!("MODEL_HASH={first_hash:016x}");
}

#[test]
fn concurrent_session_reads_are_safe() {
    let _guard = BOOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let doc = zshift_fixture();
    let mut session = Session::from_document(&doc);
    session.add_view("plan:L1@1.2");
    session.add_view("elevation:s");
    let session = Arc::new(session);
    let ids: Vec<EntityId> = session.solid_ids().iter().map(|&(_, id)| id).collect();
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let s = Arc::clone(&session);
            let ids = ids.clone();
            std::thread::spawn(move || {
                for eid in &ids {
                    let _ = s.db().get::<bim_model::query::ElementSolid>(eid);
                    let _ = s.wall_layers_by_id(*eid);
                }
                assert!(s.svg("plan:L1@1.2").is_some());
                assert!(s.svg("elevation:s").is_some());
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}
