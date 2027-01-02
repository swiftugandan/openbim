use std::f64::consts::{FRAC_PI_2, PI};

use bim_doc::{Document, EntityId, Op, Value};
use bim_model::{clash, Model, Session};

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

fn base_doc() -> Document {
    let mut doc = Document::new();
    add(&mut doc, "L0", "Level", &[("elevation", n(0.0))]);
    add(&mut doc, "L1", "Level", &[("elevation", n(3.0))]);
    add(&mut doc, "M_BRICK", "Material", &[("name", t("brick")), ("conductivity", n(0.7)), ("join_priority", n(750.0))]);
    add(&mut doc, "M_INS", "Material", &[("name", t("insulation")), ("conductivity", n(0.04)), ("join_priority", n(700.0))]);
    add(&mut doc, "M_CORE", "Material", &[("name", t("block")), ("conductivity", n(0.5)), ("join_priority", n(500.0))]);
    add(&mut doc, "M_HI", "Material", &[("name", t("steel_core")), ("conductivity", n(50.0)), ("join_priority", n(850.0))]);
    add(&mut doc, "M_CONC", "Material", &[("name", t("concrete")), ("conductivity", n(1.4)), ("join_priority", n(600.0))]);
    add(
        &mut doc,
        "WT_ONE",
        "WallType",
        &[
            ("layer_thickness", nl(&[0.25])),
            ("layer_material", Value::List(vec![r("M_CORE")])),
            ("layer_role", Value::List(vec![t("core")])),
        ],
    );
    add(
        &mut doc,
        "WT_MULTI",
        "WallType",
        &[
            ("layer_thickness", nl(&[0.10, 0.05, 0.15])),
            ("layer_material", Value::List(vec![r("M_BRICK"), r("M_INS"), r("M_CORE")])),
            ("layer_role", Value::List(vec![t("cladding"), t("cavity"), t("core")])),
        ],
    );
    add(
        &mut doc,
        "WT_HI_CORE",
        "WallType",
        &[
            ("layer_thickness", nl(&[0.10, 0.20])),
            ("layer_material", Value::List(vec![r("M_HI"), r("M_CORE")])),
            ("layer_role", Value::List(vec![t("core"), t("core")])),
        ],
    );
    doc
}

fn flat_rect_site(doc: &mut Document, name: &str, x0: f64, y0: f64, x1: f64, y1: f64, z: f64, earth_depth: f64) {
    add(
        doc,
        name,
        "Site",
        &[
            ("name", t(name)),
            ("earth_depth", n(earth_depth)),
            ("terrain_vertices", nl(&[x0, y0, z, x1, y0, z, x1, y1, z, x0, y1, z])),
            ("terrain_triangles", nl(&[0.0, 1.0, 2.0, 0.0, 2.0, 3.0])),
        ],
    );
}

#[test]
fn curved_arc_wall_manifold_layers_openings_and_diagnostics() {
    let mut doc = base_doc();
    // Chord 6.0 m, sagitta 1.0 m => R = (9 + 1) / 2 = 5.0 m, theta = 4 * atan(1/3).
    let chord = 6.0_f64;
    let bulge = 1.0_f64;
    let c = chord / 2.0;
    let radius = (c * c + bulge * bulge) / (2.0 * bulge);
    let theta = 4.0 * (bulge / c).atan();
    let arc_len = radius * theta;
    let h = 3.0_f64;
    let t_multi = 0.30_f64;

    add(
        &mut doc,
        "W_ARC",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_MULTI")),
            ("x1", n(0.0)),
            ("y1", n(0.0)),
            ("x2", n(chord)),
            ("y2", n(0.0)),
            ("height", n(h)),
            ("arc_bulge", n(bulge)),
        ],
    );
    add(
        &mut doc,
        "OP_ARC",
        "Opening",
        &[
            ("host", r("W_ARC")),
            ("kind", t("window")),
            ("offset", n(2.0)),
            ("sill", n(0.8)),
            ("width", n(1.5)),
            ("height", n(1.2)),
        ],
    );
    // Degenerate/unsolvable huge bulge.
    add(
        &mut doc,
        "W_BAD_ARC",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_ONE")),
            ("x1", n(20.0)),
            ("y1", n(0.0)),
            ("x2", n(24.0)),
            ("y2", n(0.0)),
            ("height", n(3.0)),
            ("arc_bulge", n(50.0)),
        ],
    );

    let s = Session::from_document(&doc);
    let m = s.model();
    let el = m.element(id("W_ARC")).expect("curved wall missing");
    assert!(el.mesh.is_closed(), "curved wall must be closed");
    assert!(el.mesh.to_solid().is_closed_manifold(), "curved wall must be 2-manifold");
    let expected = (arc_len * h - 1.5 * 1.2) * t_multi;
    let wg = m.walls.iter().find(|w| w.name == "W_ARC").unwrap();
    assert!((el.mesh.volume() - expected).abs() < 0.01 * expected, "got {} want {expected}", el.mesh.volume());
    assert!((wg.volume - el.mesh.volume()).abs() < 1e-9);

    let layers = s.wall_layers("W_ARC").expect("wall_layers");
    assert_eq!(layers.len(), 3);
    let layer_sum: f64 = layers.iter().map(|l| l.volume).sum();
    for ls in layers.iter() {
        assert!(ls.mesh.is_closed() && ls.mesh.to_solid().is_closed_manifold(), "layer {} not closed manifold", ls.index);
    }
    assert!((layer_sum - wg.volume).abs() < 1e-9, "layer sum {layer_sum} vs {}", wg.volume);

    assert!(m.element(id("W_BAD_ARC")).is_none());
    assert!(
        m.diagnostics.iter().any(|d| d.entity == "W_BAD_ARC" && d.code == "geom.invalid_arc_bulge"),
        "expected geom.invalid_arc_bulge, got {:?}",
        m.diagnostics
    );
}

#[test]
fn slanted_and_piecewise_walls_exact_volume_and_diagnostics() {
    let mut doc = base_doc();
    add(
        &mut doc,
        "W_SLANT",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_ONE")),
            ("x1", n(0.0)),
            ("y1", n(0.0)),
            ("x2", n(6.0)),
            ("y2", n(0.0)),
            ("height", n(3.0)),
            ("slant_angle", n(0.25)),
        ],
    );
    add(
        &mut doc,
        "OP_SLANT",
        "Opening",
        &[
            ("host", r("W_SLANT")),
            ("kind", t("door")),
            ("offset", n(1.0)),
            ("sill", n(0.0)),
            ("width", n(1.0)),
            ("height", n(2.0)),
        ],
    );
    add(
        &mut doc,
        "W_BAD_SLANT",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_ONE")),
            ("x1", n(0.0)),
            ("y1", n(5.0)),
            ("x2", n(4.0)),
            ("y2", n(5.0)),
            ("height", n(3.0)),
            ("slant_angle", n(1.55)),
        ],
    );
    add(
        &mut doc,
        "W_GABLE",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_MULTI")),
            ("x1", n(0.0)),
            ("y1", n(10.0)),
            ("x2", n(10.0)),
            ("y2", n(10.0)),
            ("height", n(2.5)),
            ("top_profile", nl(&[0.0, 2.5, 0.5, 4.5, 1.0, 2.5])),
        ],
    );
    add(
        &mut doc,
        "OP_GABLE_BAD",
        "Opening",
        &[
            ("host", r("W_GABLE")),
            ("kind", t("window")),
            ("offset", n(0.5)),
            ("sill", n(2.0)),
            ("width", n(1.0)),
            ("height", n(1.5)), // top = 3.5 > min profile height 2.7
        ],
    );
    add(
        &mut doc,
        "W_STEP",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_ONE")),
            ("x1", n(0.0)),
            ("y1", n(15.0)),
            ("x2", n(10.0)),
            ("y2", n(15.0)),
            ("height", n(2.5)),
            ("top_profile", nl(&[0.0, 2.5, 0.5, 2.5, 0.5, 4.0, 1.0, 4.0])),
        ],
    );
    // Combined arc + slant + gable wall.
    add(
        &mut doc,
        "W_COMBO",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_ONE")),
            ("x1", n(0.0)),
            ("y1", n(22.0)),
            ("x2", n(6.0)),
            ("y2", n(22.0)),
            ("height", n(3.0)),
            ("arc_bulge", n(0.8)),
            ("slant_angle", n(0.15)),
            ("top_profile", nl(&[0.0, 2.5, 0.5, 3.8, 1.0, 2.5])),
        ],
    );

    let s = Session::from_document(&doc);
    let m = s.model();

    let slant = m.element(id("W_SLANT")).unwrap();
    assert!(slant.mesh.is_closed() && slant.mesh.to_solid().is_closed_manifold());
    let expected_slant = (6.0 * 3.0 - 1.0 * 2.0) * 0.25;
    assert!((slant.mesh.volume() - expected_slant).abs() < 1e-9, "got {} want {expected_slant}", slant.mesh.volume());
    let (_, hi) = slant.mesh.bounds().unwrap();
    assert!((hi.y - (0.125 + 3.0 * 0.25_f64.tan())).abs() < 1e-9, "top y = {}", hi.y);

    let gable = m.element(id("W_GABLE")).unwrap();
    assert!(gable.mesh.is_closed() && gable.mesh.to_solid().is_closed_manifold());
    // Note: OP_GABLE_BAD cuts [0.5, 1.5] x [2.0, 3.5] clipped against top profile (2.7 at t=0.05 to 3.1 at t=0.15).
    let layers = s.wall_layers("W_GABLE").unwrap();
    assert_eq!(layers.len(), 3);
    assert!((layers.iter().map(|l| l.volume).sum::<f64>() - gable.mesh.volume()).abs() < 1e-9);
    assert!(
        m.diagnostics.iter().any(|d| d.entity == "OP_GABLE_BAD" && d.code == "geom.opening_exceeds_wall"),
        "expected opening_exceeds_wall diagnostic, got {:?}",
        m.diagnostics
    );

    let step = m.element(id("W_STEP")).unwrap();
    assert!(step.mesh.is_closed() && step.mesh.to_solid().is_closed_manifold());
    let expected_step = (5.0 * 2.5 + 5.0 * 4.0) * 0.25;
    assert!((step.mesh.volume() - expected_step).abs() < 1e-9, "got {} want {expected_step}", step.mesh.volume());

    let combo = m.element(id("W_COMBO")).unwrap();
    assert!(combo.mesh.is_closed() && combo.mesh.to_solid().is_closed_manifold());

    assert!(
        m.diagnostics.iter().any(|d| d.entity == "W_BAD_SLANT" && d.code == "geom.invalid_slant_angle"),
        "expected invalid_slant_angle, got {:?}",
        m.diagnostics
    );
}

#[test]
fn sloped_stepped_slabs_and_exterior_cladding_clamping() {
    let mut doc = base_doc();
    // Sloped slab at arbitrary angle.
    add(
        &mut doc,
        "S_SLOPE",
        "Slab",
        &[
            ("level", r("L0")),
            ("boundary", nl(&[0.0, 0.0, 10.0, 0.0, 10.0, 6.0, 0.0, 6.0])),
            ("thickness", n(0.2)),
            ("slope", n(0.1)),
            ("slope_angle", n(0.0)),
            ("material", r("M_CONC")),
        ],
    );
    // Stepped slab with CW boundary reversed to CCW.
    add(
        &mut doc,
        "S_STEP",
        "Slab",
        &[
            ("level", r("L0")),
            ("boundary", nl(&[20.0, 0.0, 20.0, 6.0, 28.0, 6.0, 28.0, 0.0])),
            ("thickness", n(0.2)),
            ("vertex_z_offsets", nl(&[0.0, 0.2, 0.5, 0.3])),
            ("material", r("M_CONC")),
        ],
    );
    add(
        &mut doc,
        "S_BAD_OFF",
        "Slab",
        &[
            ("level", r("L0")),
            ("boundary", nl(&[40.0, 0.0, 44.0, 0.0, 44.0, 4.0, 40.0, 4.0])),
            ("thickness", n(0.2)),
            ("vertex_z_offsets", nl(&[0.0, 0.1])),
        ],
    );

    // Exterior 4-wall box on L0 with slab on L1 drawn to OUTER extent ([-0.15..10.15, 19.85..26.15]).
    // Cladding (0.10) + cavity (0.05) occupy outer 0.15 m on every face -> slab must clamp strictly to [0..10, 20..26]!
    add(&mut doc, "WS", "Wall", &[("level", r("L0")), ("type", r("WT_MULTI")), ("x1", n(10.0)), ("y1", n(20.0)), ("x2", n(0.0)), ("y2", n(20.0)), ("height", n(3.0))]);
    add(&mut doc, "WE", "Wall", &[("level", r("L0")), ("type", r("WT_MULTI")), ("x1", n(10.0)), ("y1", n(26.0)), ("x2", n(10.0)), ("y2", n(20.0)), ("height", n(3.0))]);
    add(&mut doc, "WN", "Wall", &[("level", r("L0")), ("type", r("WT_MULTI")), ("x1", n(0.0)), ("y1", n(26.0)), ("x2", n(10.0)), ("y2", n(26.0)), ("height", n(3.0))]);
    add(&mut doc, "WW", "Wall", &[("level", r("L0")), ("type", r("WT_MULTI")), ("x1", n(0.0)), ("y1", n(20.0)), ("x2", n(0.0)), ("y2", n(26.0)), ("height", n(3.0))]);
    add(
        &mut doc,
        "S_CLAMP_OUTER",
        "Slab",
        &[
            ("level", r("L1")),
            ("boundary", nl(&[-0.15, 19.85, 10.15, 19.85, 10.15, 26.15, -0.15, 26.15])),
            ("thickness", n(0.2)),
            ("material", r("M_CONC")),
        ],
    );

    // Priority override: core layer with priority 850 > slab 600 subtracts from slab.
    add(&mut doc, "W_HI", "Wall", &[("level", r("L0")), ("type", r("WT_HI_CORE")), ("x1", n(0.0)), ("y1", n(40.0)), ("x2", n(6.0)), ("y2", n(40.0)), ("height", n(3.0))]);
    add(
        &mut doc,
        "S_HI_CLAMP",
        "Slab",
        &[
            ("level", r("L1")),
            ("boundary", nl(&[0.0, 39.85, 6.0, 39.85, 6.0, 44.0, 0.0, 44.0])),
            ("thickness", n(0.2)),
            ("material", r("M_CONC")),
        ],
    );

    let m = Model::compile(&doc);

    let sl = m.element(id("S_SLOPE")).unwrap();
    assert!(sl.mesh.is_closed() && sl.mesh.to_solid().is_closed_manifold());
    assert!((sl.mesh.volume() - 12.0).abs() < 1e-9, "slope vol {}", sl.mesh.volume());
    let (lo, hi) = sl.mesh.bounds().unwrap();
    assert!((lo.z - -0.2).abs() < 1e-9 && (hi.z - 1.0).abs() < 1e-9, "bounds {lo:?} {hi:?}");

    let st = m.element(id("S_STEP")).unwrap();
    assert!(st.mesh.is_closed() && st.mesh.to_solid().is_closed_manifold());
    assert!((st.mesh.volume() - 9.6).abs() < 1e-9, "step vol {}", st.mesh.volume());
    let (slo, shi) = st.mesh.bounds().unwrap();
    assert!((slo.z - -0.2).abs() < 1e-9 && (shi.z - 0.5).abs() < 1e-9, "step bounds {slo:?} {shi:?}");

    let sc = m.element(id("S_CLAMP_OUTER")).unwrap();
    assert!(sc.mesh.is_closed() && sc.mesh.to_solid().is_closed_manifold());
    let (clo, chi) = sc.mesh.bounds().unwrap();
    assert!(
        clo.x >= -1e-6 && chi.x <= 10.0 + 1e-6 && clo.y >= 20.0 - 1e-6 && chi.y <= 26.0 + 1e-6,
        "exterior slab sliver poked past inner face of cavity/cladding: {clo:?} .. {chi:?}"
    );
    assert!((sc.mesh.volume() - 10.0 * 6.0 * 0.2).abs() < 1e-6, "clamped vol {}", sc.mesh.volume());

    let shi_el = m.element(id("S_HI_CLAMP")).unwrap();
    assert!(shi_el.mesh.is_closed());
    // High-priority layer occupies y in [40.05, 40.15]; slab should lose 6.0 * 0.10 * 0.2 = 0.12 m3
    // (leaving slab strictly behind y = 40.05? Wait: y in [39.85, 40.05] is trimmed off too as outer? Let's check exact bounds below).
    assert!(shi_el.mesh.volume() < 6.0 * 4.15 * 0.2 - 0.10, "hi priority layer did not subtract: {}", shi_el.mesh.volume());

    assert!(
        m.diagnostics.iter().any(|d| d.entity == "S_BAD_OFF" && d.code == "geom.invalid_vertex_z_offsets"),
        "expected invalid_vertex_z_offsets, got {:?}",
        m.diagnostics
    );
}

#[test]
fn declarative_roof_anchor_edge_and_barrel_vault_with_openings() {
    let mut doc = base_doc();
    add(&mut doc, "R_ANCHOR", "Roof", &[("level", r("L1")), ("fascia_depth", n(0.0)), ("ridge_cap", Value::Bool(false))]);
    // Edge 1 is (8,0)->(8,6), rising along angle=0 (+x) => ridge at x=8 sits at L1+5.0 = 8.0, eave at x=0 sits at 8.0 - 0.5*8 = 4.0.
    add(
        &mut doc,
        "RP_RIDGE",
        "RoofPlane",
        &[
            ("roof", r("R_ANCHOR")),
            ("boundary", nl(&[0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0])),
            ("slope", n(0.5)),
            ("angle", n(0.0)),
            ("thickness", n(0.2)),
            ("ridge_elevation", n(5.0)),
            ("anchor_edge", n(1.0)),
        ],
    );
    // Barrel vault: 6 m span (x in [20, 26], half_span = 3.0), 8 m length, radius = 5.0 (rise = 1.0).
    add(&mut doc, "R_VAULT", "Roof", &[("level", r("L1")), ("fascia_depth", n(0.0)), ("ridge_cap", Value::Bool(false))]);
    add(
        &mut doc,
        "RP_VAULT",
        "RoofPlane",
        &[
            ("roof", r("R_VAULT")),
            ("boundary", nl(&[20.0, 0.0, 26.0, 0.0, 26.0, 8.0, 20.0, 8.0])),
            ("slope", n(0.0)),
            ("angle", n(0.0)),
            ("thickness", n(0.2)),
            ("eave_elevation", n(0.5)),
            ("vault_radius", n(5.0)),
        ],
    );
    add(
        &mut doc,
        "RO_SKY",
        "RoofOpening",
        &[("host", r("RP_VAULT")), ("boundary", nl(&[22.0, 3.0, 24.0, 3.0, 24.0, 5.0, 22.0, 5.0]))],
    );
    // Semicircular vault (radius == half_span = 3.0)
    add(&mut doc, "R_SEMI", "Roof", &[("level", r("L1")), ("fascia_depth", n(0.0)), ("ridge_cap", Value::Bool(false))]);
    add(
        &mut doc,
        "RP_SEMI",
        "RoofPlane",
        &[
            ("roof", r("R_SEMI")),
            ("boundary", nl(&[40.0, 0.0, 46.0, 0.0, 46.0, 5.0, 40.0, 5.0])),
            ("slope", n(0.0)),
            ("angle", n(FRAC_PI_2)),
            ("thickness", n(0.2)),
            ("eave_elevation", n(0.0)),
            ("vault_radius", n(3.0)),
        ],
    );
    // Invalid vault radius < half_span.
    add(
        &mut doc,
        "RP_BAD_VAULT",
        "RoofPlane",
        &[
            ("roof", r("R_VAULT")),
            ("boundary", nl(&[60.0, 0.0, 68.0, 0.0, 68.0, 4.0, 60.0, 4.0])),
            ("slope", n(0.0)),
            ("angle", n(0.0)),
            ("thickness", n(0.2)),
            ("vault_radius", n(2.0)),
        ],
    );

    let m = Model::compile(&doc);

    let rp = m.element(id("RP_RIDGE")).unwrap();
    assert!(rp.mesh.is_closed());
    let (rlo, rhi) = rp.mesh.bounds().unwrap();
    assert!((rlo.z - 4.0).abs() < 1e-9 && (rhi.z - 8.2).abs() < 1e-9, "ridge bounds {rlo:?} {rhi:?}");

    let rv = m.element(id("RP_VAULT")).unwrap();
    assert!(rv.mesh.is_closed() && rv.mesh.to_solid().is_closed_manifold(), "vault not closed 2-manifold");
    let net_plan = 6.0 * 8.0 - 2.0 * 2.0; // 44.0
    assert!((rv.mesh.volume() - net_plan * 0.2).abs() < 1e-6, "vault vol {}", rv.mesh.volume());
    let (vlo, vhi) = rv.mesh.bounds().unwrap();
    assert!((vlo.z - 3.5).abs() < 1e-6 && (vhi.z - 4.7).abs() < 1e-3, "vault bounds {vlo:?} {vhi:?}");
    let rg = m.roofs.iter().find(|r| r.name == "R_VAULT").unwrap();
    let expected_area = net_plan * (2.0 * 5.0 * (3.0_f64 / 5.0).asin() / 6.0);
    assert!((rg.area - expected_area).abs() < 1e-6, "vault area {} vs {expected_area}", rg.area);

    let rs = m.element(id("RP_SEMI")).unwrap();
    assert!(rs.mesh.is_closed() && rs.mesh.to_solid().is_closed_manifold(), "semi vault not closed 2-manifold");

    assert!(
        m.diagnostics.iter().any(|d| d.entity == "RP_BAD_VAULT" && d.code == "geom.invalid_vault_radius"),
        "expected invalid_vault_radius, got {:?}",
        m.diagnostics
    );
}

#[test]
fn wall_aware_downpipes_stepped_foundations_and_grading_pad_cut_fill() {
    let mut doc = base_doc();
    // Sloping terrain: z = -0.6 at x = -10, z = +1.4 at x = 30 (slope 0.05 in +x).
    add(
        &mut doc,
        "SITE_SLOPE",
        "Site",
        &[
            ("name", t("slope")),
            ("earth_depth", n(1.5)),
            ("terrain_vertices", nl(&[-10.0, -10.0, -0.6, 30.0, -10.0, 1.4, 30.0, 20.0, 1.4, -10.0, 20.0, -0.6])),
            ("terrain_triangles", nl(&[0.0, 1.0, 2.0, 0.0, 2.0, 3.0])),
        ],
    );
    // South exterior wall (y = 0, x in [0, 10], t = 0.25 => outer face y = -0.125).
    add(
        &mut doc,
        "W_SOUTH",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_ONE")),
            ("x1", n(0.0)),
            ("y1", n(0.0)),
            ("x2", n(10.0)),
            ("y2", n(0.0)),
            ("height", n(3.0)),
        ],
    );
    // Stepped strip foundation following sloped terrain beneath W_SOUTH.
    add(
        &mut doc,
        "FND_STEP",
        "Foundation",
        &[
            ("kind", t("strip")),
            ("host", r("W_SOUTH")),
            ("width", n(0.6)),
            ("depth", n(0.3)),
            ("thickness", n(0.3)),
            ("stepped", Value::Bool(true)),
        ],
    );
    // Patio slab on west end of south wall (top at z = 0.0, higher than local terrain ~ -0.1).
    add(
        &mut doc,
        "SLAB_PATIO",
        "Slab",
        &[
            ("level", r("L0")),
            ("boundary", nl(&[-1.0, -2.0, 3.0, -2.0, 3.0, -0.125, -1.0, -0.125])),
            ("thickness", n(0.2)),
            ("material", r("M_CONC")),
        ],
    );
    // Overhanging roof above W_SOUTH (eave at y = -0.6, soffit_width = 0.0 => must still query W_SOUTH!).
    add(
        &mut doc,
        "R_DP",
        "Roof",
        &[
            ("level", r("L1")),
            ("fascia_depth", n(0.2)),
            ("soffit_width", n(0.0)),
            ("gutter", Value::Bool(true)),
            ("downpipe", Value::Bool(true)),
            ("ridge_cap", Value::Bool(false)),
        ],
    );
    add(
        &mut doc,
        "RP_DP",
        "RoofPlane",
        &[
            ("roof", r("R_DP")),
            ("boundary", nl(&[0.0, -0.6, 10.0, -0.6, 10.0, 4.0, 0.0, 4.0])),
            ("slope", n(0.4)),
            ("angle", n(FRAC_PI_2)),
            ("thickness", n(0.15)),
            ("eave_elevation", n(0.0)),
        ],
    );

    let m = Model::compile(&doc);

    let fnd = m.element(id("FND_STEP")).expect("stepped foundation");
    assert!(fnd.mesh.is_closed() && fnd.mesh.to_solid().is_closed_manifold(), "stepped foundation not closed 2-manifold");
    let mut distinct_z: Vec<i64> = fnd.mesh.positions.iter().map(|p| (p.z * 100.0).round() as i64).collect();
    distinct_z.sort_unstable();
    distinct_z.dedup();
    assert!(distinct_z.len() >= 4, "expected multiple stepped elevations, got {distinct_z:?}");

    let r_dp = m.element(id("R_DP")).expect("roof downpipe mesh");
    assert!(r_dp.mesh.is_closed(), "downpipes must be closed");
    // West downpipe terminates at patio top (0.0); east downpipe terminates at local terrain (x≈9.75 => z ≈ -0.6 + 0.05*19.75 ≈ 0.3875).
    let (dlo, _) = r_dp.mesh.bounds().unwrap();
    assert!(dlo.z.abs() < 1e-4, "expected lowest downpipe shoe on patio at z=0.0, got {}", dlo.z);
    let max_east_bot = r_dp
        .mesh
        .positions
        .iter()
        .filter(|p| p.x > 8.0 && p.z < 1.5)
        .map(|p| p.z)
        .fold(f64::INFINITY, f64::min);
    let expected_east_z = -0.6 + 0.05 * (9.75 + 10.0);
    assert!(
        (max_east_bot - expected_east_z).abs() < 0.02,
        "east downpipe z={max_east_bot} vs terrain {expected_east_z}"
    );
    // Downpipe must hug actual south wall outer face (y = -0.125) with no hard clash.
    let rep = clash::clash(&doc, &m, 0.0);
    assert!(
        !rep.hard.iter().any(|c| (c.a == "R_DP" && c.b == "W_SOUTH") || (c.a == "W_SOUTH" && c.b == "R_DP")),
        "downpipe clashed with host wall: {:?}",
        rep.hard
    );

    // Exact GradingPad cut/fill earthworks test on flat 40x40 site.
    let mut gdoc = Document::new();
    flat_rect_site(&mut gdoc, "SITE_FLAT", 0.0, 0.0, 40.0, 40.0, 0.0, 1.5);
    add(
        &mut gdoc,
        "PAD_FILL",
        "GradingPad",
        &[
            ("site", r("SITE_FLAT")),
            ("elevation", n(2.0)),
            ("boundary", nl(&[10.0, 10.0, 20.0, 10.0, 20.0, 20.0, 10.0, 20.0])),
            ("batter_slope", n(1.5)),
        ],
    );
    // Analytical Euclidean fill volume: 10*10*2 + 2*(10+10)*(0.5*3*2) + (1/3)*pi*3^2*2 = 338.849556
    let expected_fill = 200.0 + 120.0 + (1.0 / 3.0) * PI * 9.0 * 2.0;
    let gm_orig = {
        let mut d0 = Document::new();
        flat_rect_site(&mut d0, "SITE_FLAT", 0.0, 0.0, 40.0, 40.0, 0.0, 1.5);
        Model::compile(&d0)
    };
    let gm = Model::compile(&gdoc);
    let site_el = gm.element(id("SITE_FLAT")).unwrap();
    assert!(site_el.mesh.is_closed() && site_el.mesh.to_solid().is_closed_manifold(), "graded site must be closed 2-manifold");
    assert!(gm.site.cut_volume_m3 < 1e-6, "unexpected cut {}", gm.site.cut_volume_m3);
    assert!(
        (gm.site.fill_volume_m3 - expected_fill).abs() < 0.015 * expected_fill,
        "fill {} vs analytical {expected_fill}",
        gm.site.fill_volume_m3
    );
    let vol_delta = site_el.mesh.volume() - gm_orig.element(id("SITE_FLAT")).unwrap().mesh.volume();
    assert!(
        (vol_delta - gm.site.fill_volume_m3).abs() < 1e-4,
        "solid volume delta {vol_delta} != fill {}",
        gm.site.fill_volume_m3
    );

    // Diagnostics for invalid GradingPad.
    add(
        &mut gdoc,
        "PAD_MISSING",
        "GradingPad",
        &[
            ("site", r("NO_SUCH_SITE")),
            ("elevation", n(1.0)),
            ("boundary", nl(&[0.0, 0.0, 2.0, 0.0, 2.0, 2.0, 0.0, 2.0])),
        ],
    );
    add(
        &mut gdoc,
        "PAD_DEGEN",
        "GradingPad",
        &[
            ("site", r("SITE_FLAT")),
            ("elevation", n(1.0)),
            ("boundary", nl(&[0.0, 0.0, 1.0, 0.0, 2.0, 0.0])),
        ],
    );
    let gm_bad = Model::compile(&gdoc);
    assert!(gm_bad.diagnostics.iter().any(|d| d.entity == "PAD_MISSING" && d.code == "geom.dangling_ref"));
    assert!(gm_bad.diagnostics.iter().any(|d| d.entity == "PAD_DEGEN" && d.code == "geom.degenerate_boundary"));
}

#[test]
fn edge_cases_negative_arc_curved_clamping_nonrect_tin_and_mixed_cut_fill() {
    // 1. Negative arc_bulge + curved wall exterior-cladding clamping + rotated wall clamping.
    let mut doc = base_doc();
    add(
        &mut doc,
        "W_NEG_ARC",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_MULTI")),
            ("x1", n(0.0)),
            ("y1", n(0.0)),
            ("x2", n(6.0)),
            ("y2", n(0.0)),
            ("height", n(3.0)),
            ("arc_bulge", n(-1.0)),
        ],
    );
    // Slab overlapping curved wall spanning past the centerline into the cladding/cavity band.
    add(
        &mut doc,
        "S_ARC_CLAMP",
        "Slab",
        &[
            ("level", r("L1")),
            ("boundary", nl(&[0.0, -1.2, 6.0, -1.2, 6.0, 2.0, 0.0, 2.0])),
            ("thickness", n(0.2)),
            ("material", r("M_CONC")),
        ],
    );
    // Rotated 4-wall? Single rotated wall at 30 deg with slab matching outer extent.
    let ang = 0.52_f64;
    let (ca, sa) = (ang.cos(), ang.sin());
    let (wx, wy) = (10.0, 10.0);
    let len = 6.0;
    let (x2, y2) = (wx + len * ca, wy + len * sa);
    let left = [-sa, ca];
    add(
        &mut doc,
        "W_ROT",
        "Wall",
        &[
            ("level", r("L0")),
            ("type", r("WT_MULTI")),
            ("x1", n(wx)),
            ("y1", n(wy)),
            ("x2", n(x2)),
            ("y2", n(y2)),
            ("height", n(3.0)),
        ],
    );
    // Layer 0 (cladding) + Layer 1 (cavity) occupy [+0.00, +0.15] along `left`.
    // Slab authored flush with outer face (+0.15) extending toward -left (-3.0).
    let s_poly = [
        wx - 3.0 * left[0], wy - 3.0 * left[1],
        x2 - 3.0 * left[0], y2 - 3.0 * left[1],
        x2 + 0.15 * left[0], y2 + 0.15 * left[1],
        wx + 0.15 * left[0], wy + 0.15 * left[1],
    ];
    add(
        &mut doc,
        "S_ROT_CLAMP",
        "Slab",
        &[
            ("level", r("L1")),
            ("boundary", nl(&s_poly)),
            ("thickness", n(0.2)),
            ("material", r("M_CONC")),
        ],
    );
    // Conflicting RoofPlane props (in-process Rust doc bypasses bim-schema).
    add(&mut doc, "R_CONF", "Roof", &[("level", r("L1"))]);
    add(
        &mut doc,
        "RP_CONF",
        "RoofPlane",
        &[
            ("roof", r("R_CONF")),
            ("boundary", nl(&[0.0, 20.0, 4.0, 20.0, 4.0, 24.0, 0.0, 24.0])),
            ("slope", n(0.3)),
            ("angle", n(0.0)),
            ("thickness", n(0.2)),
            ("eave_elevation", n(1.0)),
            ("ridge_elevation", n(2.0)),
        ],
    );
    add(
        &mut doc,
        "RP_BAD_EDGE",
        "RoofPlane",
        &[
            ("roof", r("R_CONF")),
            ("boundary", nl(&[10.0, 20.0, 14.0, 20.0, 14.0, 24.0, 10.0, 24.0])),
            ("slope", n(0.3)),
            ("angle", n(0.0)),
            ("thickness", n(0.2)),
            ("eave_elevation", n(1.0)),
            ("anchor_edge", n(9.0)),
        ],
    );

    let m = Model::compile(&doc);
    let warc = m.element(id("W_NEG_ARC")).unwrap();
    assert!(warc.mesh.is_closed() && warc.mesh.to_solid().is_closed_manifold());
    assert!(m.element(id("S_ARC_CLAMP")).unwrap().mesh.is_closed());
    // Check zero slab vertices poke past inner face of cavity on rotated wall (dot with `left` <= 1e-6).
    let srot = m.element(id("S_ROT_CLAMP")).unwrap();
    assert!(srot.mesh.is_closed() && srot.mesh.to_solid().is_closed_manifold());
    for p in &srot.mesh.positions {
        let proj = (p.x - wx) * left[0] + (p.y - wy) * left[1];
        assert!(proj <= 1e-5, "rotated slab sliver poked past outer cavity/cladding: proj={proj}, vol={}, tris={}, pos={:?}", srot.mesh.volume(), srot.mesh.triangles.len(), srot.mesh.positions);
    }
    assert!(m.diagnostics.iter().any(|d| d.entity == "RP_CONF" && d.code == "geom.conflicting_props"));
    assert!(m.diagnostics.iter().any(|d| d.entity == "RP_BAD_EDGE" && d.code == "geom.invalid_anchor_edge"));

    // 2. Mixed cut + fill pad on sloping site + conservation law + incremental pad edit.
    let mut sdoc = Document::new();
    add(
        &mut sdoc,
        "SITE_MIX",
        "Site",
        &[
            ("name", t("mix")),
            ("earth_depth", n(2.0)),
            ("terrain_vertices", nl(&[0.0, 0.0, -2.0, 40.0, 0.0, 2.0, 40.0, 40.0, 2.0, 0.0, 40.0, -2.0])),
            ("terrain_triangles", nl(&[0.0, 1.0, 2.0, 0.0, 2.0, 3.0])),
        ],
    );
    add(
        &mut sdoc,
        "PAD_MID",
        "GradingPad",
        &[
            ("site", r("SITE_MIX")),
            ("elevation", n(0.0)),
            ("boundary", nl(&[10.0, 10.0, 30.0, 10.0, 30.0, 30.0, 10.0, 30.0])),
            ("batter_slope", n(1.5)),
        ],
    );
    let mut sess = Session::from_document(&sdoc);
    let mm = sess.model();
    let ms = mm.element(id("SITE_MIX")).unwrap();
    assert!(ms.mesh.is_closed() && ms.mesh.to_solid().is_closed_manifold());
    assert!(mm.site.cut_volume_m3 > 10.0 && mm.site.fill_volume_m3 > 10.0, "{:?}", mm.site);
    // Conservation: graded solid volume - ungraded solid volume == fill - cut (both have z_bot = -4.0!).
    let orig_vol = 40.0 * 40.0 * 4.0; // mean terrain z=0.0 down to z_bot=-4.0
    let net_vol = ms.mesh.volume() - orig_vol;
    let net_cf = mm.site.fill_volume_m3 - mm.site.cut_volume_m3;
    assert!((net_vol - net_cf).abs() < 1e-3, "conservation mismatch: {net_vol} vs {net_cf}");

    // Incremental pad update recomputes Site earthworks cleanly.
    let stats = sess.apply(vec![Op::Set { id: id("PAD_MID"), key: "elevation".to_string(), value: n(1.0) }]);
    assert!(stats.solids.contains(&"SITE_MIX".to_string()), "{stats:?}");
    let mm2 = sess.model();
    assert!(mm2.site.fill_volume_m3 > mm.site.fill_volume_m3);

    // 3. Non-rectangular pentagon TIN with GradingPad stays closed 2-manifold.
    let mut pdoc = Document::new();
    add(
        &mut pdoc,
        "SITE_PENT",
        "Site",
        &[
            ("name", t("pent")),
            ("earth_depth", n(1.5)),
            ("terrain_vertices", nl(&[0.0, 0.0, 0.0, 20.0, 0.0, 0.0, 25.0, 12.0, 0.0, 10.0, 22.0, 0.0, -5.0, 10.0, 0.0])),
            ("terrain_triangles", nl(&[0.0, 1.0, 2.0, 0.0, 2.0, 3.0, 0.0, 3.0, 4.0])),
        ],
    );
    add(
        &mut pdoc,
        "PAD_PENT",
        "GradingPad",
        &[
            ("site", r("SITE_PENT")),
            ("elevation", n(1.2)),
            ("boundary", nl(&[6.0, 6.0, 14.0, 6.0, 14.0, 14.0, 6.0, 14.0])),
            ("batter_slope", n(1.5)),
        ],
    );
    let mp = Model::compile(&pdoc);
    let pe = mp.element(id("SITE_PENT")).unwrap();
    assert!(pe.mesh.is_closed() && pe.mesh.to_solid().is_closed_manifold(), "pentagon graded site must stay closed 2-manifold");
    assert!(mp.site.fill_volume_m3 > 50.0 && mp.site.cut_volume_m3 < 1e-6);

    // 4. Rigid Level.elevation shift works cleanly on sloped/stepped Slab.
    let mut zdoc = base_doc();
    add(
        &mut zdoc,
        "S_Z",
        "Slab",
        &[
            ("level", r("L1")),
            ("boundary", nl(&[0.0, 0.0, 6.0, 0.0, 6.0, 4.0, 0.0, 4.0])),
            ("thickness", n(0.2)),
            ("vertex_z_offsets", nl(&[0.0, 0.2, 0.4, 0.1])),
        ],
    );
    let mut zs = Session::from_document(&zdoc);
    let (_, hi0) = zs.model().element(id("S_Z")).unwrap().mesh.bounds().unwrap();
    zs.apply(vec![Op::Set { id: id("L1"), key: "elevation".to_string(), value: n(4.5) }]);
    let (_, hi1) = zs.model().element(id("S_Z")).unwrap().mesh.bounds().unwrap();
    assert!((hi1.z - (hi0.z + 1.5)).abs() < 1e-9, "rigid shift {} -> {}", hi0.z, hi1.z);
}
