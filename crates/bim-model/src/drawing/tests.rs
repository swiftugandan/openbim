use super::*;
use bim_doc::Op;

struct B(Document);

impl B {
    fn add(&mut self, name: &str, kind: &str, props: &[(&str, Value)]) -> &mut B {
        let id = EntityId::derive(name);
        self.0.apply(Op::Create { id, kind: kind.into() }).unwrap();
        self.0.apply(Op::Set { id, key: "_name".into(), value: Value::Text(name.into()) }).unwrap();
        for (k, v) in props {
            self.0.apply(Op::Set { id, key: (*k).into(), value: v.clone() }).unwrap();
        }
        self
    }
    fn set(&mut self, name: &str, key: &str, v: Value) {
        self.0.apply(Op::Set { id: EntityId::derive(name), key: key.into(), value: v }).unwrap();
    }
}

fn n(x: f64) -> Value {
    Value::Num(x)
}
fn r(name: &str) -> Value {
    Value::Ref(EntityId::derive(name))
}

/// One 4 m × 0.2 m × 3 m wall along x on L1 (elevation 1), a 0.3 × 0.4 column, two points and a
/// dimension on the plan.
fn sample() -> B {
    let mut b = B(Document::new());
    b.add("L1", "Level", &[("elevation", n(1.0))]);
    b.add("L2", "Level", &[("elevation", n(4.0))]);
    b.add("MAT_brick", "Material", &[("name", Value::Text("brick".into()))]);
    b.add("WT", "WallType", &[
        ("layer_thickness", Value::List(vec![n(0.2)])),
        ("layer_material", Value::List(vec![r("MAT_brick")])),
    ]);
    b.add("W", "Wall", &[
        ("level", r("L1")), ("type", r("WT")),
        ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(4.0)), ("y2", n(0.0)), ("height", n(3.0)),
    ]);
    b.add("C", "Column", &[
        ("x", n(6.0)), ("y", n(2.0)), ("base", r("L1")), ("top", r("L2")),
        ("section_b", n(0.3)), ("section_h", n(0.4)),
    ]);
    b.add("P1", "Point", &[("x", n(0.0)), ("y", n(-1.0))]);
    b.add("P2", "Point", &[("x", n(4.0)), ("y", n(-1.0)), ("z", n(0.0))]);
    b.add("D", "Dimension", &[("a", r("P1")), ("b", r("P2")), ("view", Value::Text("plan:L1@1.2".into()))]);
    b
}

fn area(rings: &[Vec<P2>]) -> f64 {
    rings
        .iter()
        .map(|r| {
            let mut s = 0.0;
            for i in 0..r.len() {
                let (a, b) = (r[i], r[(i + 1) % r.len()]);
                s += a[0] * b[1] - b[0] * a[1];
            }
            0.5 * s
        })
        .sum::<f64>()
        .abs()
}

#[test]
fn view_parsing() {
    let b = sample();
    let doc = &b.0;
    let v = View::parse(doc, "plan:L1@1.2").unwrap();
    assert!(matches!(v.kind, ViewKind::Plan { z, .. } if (z - 2.2).abs() < 1e-12));
    assert!(matches!(View::parse(doc, "section:0,0,3,4").unwrap().kind, ViewKind::Section { d, .. } if (d[0] - 0.6).abs() < 1e-12));
    for side in ["n", "s", "e", "w"] {
        assert!(View::parse(doc, &format!("elevation:{side}")).is_ok());
    }
    for bad in [
        "plan:NOPE@1.2", "plan:W@1", "plan:L1", "plan:L1@x", "plan:L1@inf", "section:1,2,3", "section:1,2,1,2",
        "section:1,2,3,4,5", "section:a,b,c,d", "elevation:q", "elevation:", "isometric", "", "plan:",
    ] {
        assert!(View::parse(doc, bad).is_err(), "{bad}");
    }
}

#[test]
fn view_numbers_reject_whitespace() {
    let b = sample();
    let doc = &b.0;
    for bad in [
        "plan:L1@ 1", "plan:L1@1 ", "plan:L1@\t1", "section: 0,0,1,0", "section:0, 0,1,0", "section:0,0,1,0 ",
        "section:0,0 ,1,0", "section:0,0,1,\n0",
    ] {
        assert!(View::parse(doc, bad).is_err(), "{bad:?}");
    }
    assert!(View::parse(doc, "plan:L1@1").is_ok());
    assert!(View::parse(doc, "section:0,0,1,0").is_ok());
}

#[test]
fn section_length_overflow_is_not_called_zero() {
    let b = sample();
    let doc = &b.0;
    for bad in ["section:1e308,0,-1e308,0", "section:0,1.7e308,0,-1.7e308", "section:-1.7e308,-1.7e308,1.7e308,1.7e308"] {
        let e = View::parse(doc, bad).unwrap_err();
        assert!(e.0.contains("out of range") && !e.0.contains("zero length"), "{bad}: {e}");
    }
    let e = View::parse(doc, "section:1,2,1,2").unwrap_err();
    assert!(e.0.contains("zero length"), "{e}");
}

#[test]
fn projection_frames_match_the_spec() {
    let b = sample();
    let p = Point3::new(1.0, 2.0, 3.0);
    let cases = [
        ("plan:L1@1", [1.0, 2.0]),
        ("elevation:s", [1.0, 3.0]),
        ("elevation:n", [-1.0, 3.0]),
        ("elevation:e", [2.0, 3.0]),
        ("elevation:w", [-2.0, 3.0]),
        // u = (p - p0)·d up to a constant: d = (0.6, 0.8), so u = 0.6 + 1.6 = 2.2 (+ const).
        ("section:0,0,3,4", [2.2, 3.0]),
    ];
    for (view, want) in cases {
        let v = View::parse(&b.0, view).unwrap();
        let got = v.project(p);
        let o = v.project(Point3::ORIGIN);
        assert!((got[0] - o[0] - want[0]).abs() < 1e-12 && (got[1] - o[1] - want[1]).abs() < 1e-12, "{view}: {got:?}");
        // Viewing direction: the plan looks down, the section to the left of its line.
        let f = frame(&v.ortho())[0];
        let wantf = match view {
            "plan:L1@1" => Vec3::new(0.0, 0.0, -1.0),
            "elevation:s" => Vec3::Y,
            "elevation:n" => -Vec3::Y,
            "elevation:e" => -Vec3::X,
            "elevation:w" => Vec3::X,
            _ => Vec3::new(-0.8, 0.6, 0.0),
        };
        assert!((f - wantf).norm() < 1e-12, "{view}");
    }
}

#[test]
fn plan_cut_hatch_beyond_and_dimension() {
    let b = sample();
    let model = Model::compile(&b.0);
    let v = View::parse(&b.0, "plan:L1@1.2").unwrap();
    let d = draw(&b.0, &model, &v);
    let cut: Vec<&Item> = d.items.iter().filter(|i| i.layer == Layer::Cut).collect();
    assert_eq!(cut.len(), 2);
    for it in &cut {
        let Shape::Region(rings) = &it.shape else { panic!() };
        let want = if it.entity == "W" { 0.8 } else { 0.12 };
        assert!((area(rings) - want).abs() < 1e-9, "{}: {}", it.entity, area(rings));
        // Hatched, and every hatch point inside the region.
        let h = d.items.iter().find(|i| i.layer == Layer::Hatch && i.entity == it.entity).expect("hatch");
        let Shape::Lines(segs) = &h.shape else { panic!() };
        assert!(!segs.is_empty());
        for s in segs {
            let m = [(s[0][0] + s[1][0]) / 2.0, (s[0][1] + s[1][1]) / 2.0];
            assert!(inside(rings, m));
        }
    }
    // Beyond: only the bottom of the wall and of the column, at the outline; the outline itself is
    // on CUT, so the cap edges are dropped and nothing above the cut appears.
    for it in d.items.iter().filter(|i| matches!(i.layer, Layer::Projection | Layer::Hidden)) {
        let Shape::Lines(segs) = &it.shape else { panic!() };
        for s in segs {
            for p in s {
                assert!(p[0] > -0.11 && p[0] < 6.16 && p[1] > -0.11 && p[1] < 2.21, "{p:?}");
            }
        }
    }
    let dim = d.items.iter().find(|i| i.layer == Layer::Dimension).expect("dimension");
    assert_eq!(dim.entity, "D");
    assert!(matches!(&dim.shape, Shape::Dimension { text, .. } if text == "4000"));
    // Associative: moving a point changes the text.
    let mut b2 = sample();
    b2.set("P2", "x", n(4.2506));
    b2.set("P2", "z", n(0.0));
    let d2 = draw(&b2.0, &Model::compile(&b2.0), &v);
    let dim = d2.items.iter().find(|i| i.layer == Layer::Dimension).unwrap();
    assert!(matches!(&dim.shape, Shape::Dimension { text, .. } if text == "4251"));
    // Other views do not show it.
    let e = draw(&b.0, &model, &View::parse(&b.0, "elevation:s").unwrap());
    assert!(e.items.iter().all(|i| i.layer != Layer::Dimension && i.layer != Layer::Cut));
}

#[test]
fn plan_of_a_column_room_shows_what_lies_below() {
    // An upper plan cuts only the column; the wall (below the cut, 1..3) is beyond and visible.
    let mut b = sample();
    b.set("W", "height", n(2.0));
    let model = Model::compile(&b.0);
    let v = View::parse(&b.0, "plan:L1@2.5").unwrap();
    let d = draw(&b.0, &model, &v);
    let cut: Vec<&str> = d.items.iter().filter(|i| i.layer == Layer::Cut).map(|i| i.entity.as_str()).collect();
    assert_eq!(cut, ["C"]);
    let w = d.items.iter().find(|i| i.layer == Layer::Projection && i.entity == "W").expect("wall top beyond");
    let Shape::Lines(segs) = &w.shape else { panic!() };
    let len: f64 = segs.iter().map(|s| (s[1][0] - s[0][0]).hypot(s[1][1] - s[0][1])).sum();
    // Top and bottom outlines are both visible (the rays run along the side faces) and project
    // onto the same rectangle, drawn once.
    assert!((len - 2.0 * (4.0 + 0.2)).abs() < 1e-9, "{len}");
}

#[test]
fn elevation_has_visible_and_hidden_edges() {
    // The column moved behind the wall (seen from the south): default arch elevation hides
    // occluded edges (hidden=off); with hidden=on, the column's edges below the wall top appear
    // on HIDDEN; seen from the north the column is in front.
    let mut b = sample();
    b.set("C", "x", n(2.0));
    b.set("C", "top", r("L1"));
    b.add("L3", "Level", &[("elevation", n(5.0))]);
    b.set("C", "top", r("L3"));
    let model = Model::compile(&b.0);
    let d_off = draw(&b.0, &model, &View::parse(&b.0, "elevation:s").unwrap());
    assert!(d_off.items.iter().any(|i| i.layer == Layer::Projection && i.entity == "W"));
    assert!(d_off.items.iter().all(|i| i.layer != Layer::Hidden));
    assert!(d_off.items.iter().any(|i| i.layer == Layer::Projection && i.entity == "C"));
    let d_on = draw(&b.0, &model, &View::parse(&b.0, "elevation:s;hidden=on").unwrap());
    assert!(d_on.items.iter().any(|i| i.layer == Layer::Projection && i.entity == "W"));
    assert!(d_on.items.iter().any(|i| i.layer == Layer::Hidden && i.entity == "C"));
    assert!(d_on.items.iter().any(|i| i.layer == Layer::Projection && i.entity == "C"));
    let d_n = draw(&b.0, &model, &View::parse(&b.0, "elevation:n;hidden=on").unwrap());
    assert!(d_n.items.iter().all(|i| !(i.layer == Layer::Hidden && i.entity == "C")));
}

#[test]
fn section_clips_to_the_far_side() {
    // Section along y = 2 looking +y (left of +x): cuts the column only; the wall (y = 0) is on
    // the viewer's side and not drawn at all.
    let b = sample();
    let model = Model::compile(&b.0);
    let v = View::parse(&b.0, "section:-1,2,9,2").unwrap();
    let d = draw(&b.0, &model, &v);
    assert!(d.items.iter().all(|i| i.entity != "W"), "{:?}", d.items.iter().map(|i| &i.entity).collect::<Vec<_>>());
    let c = d.items.iter().find(|i| i.layer == Layer::Cut).unwrap();
    let Shape::Region(rings) = &c.shape else { panic!() };
    assert!((area(rings) - 0.3 * 3.0).abs() < 1e-9);
    let svg = svg::to_svg(&d);
    assert!(svg.contains("<g id=\"CUT\"") && svg.contains("data-entity=\"C\"") && svg.contains("stroke-width=\"0.5\""));
}

#[test]
fn hatch_covers_small_regions() {
    let ring = vec![[0.0, 0.0], [0.01, 0.0], [0.01, 0.01], [0.0, 0.01]];
    let h = hatch_lines(&[ring.clone()], 0.15);
    assert!(!h.is_empty());
    for s in &h {
        for p in s {
            assert!(p[0] >= -1e-12 && p[0] <= 0.01 + 1e-12 && p[1] >= -1e-12 && p[1] <= 0.01 + 1e-12);
        }
    }
    // A ring with a hole: no hatch midpoint inside the hole.
    let hole = vec![[0.3, 0.3], [0.3, 0.7], [0.7, 0.7], [0.7, 0.3]];
    let outer = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    for s in hatch_lines(&[outer, hole], 0.05) {
        let m = [(s[0][0] + s[1][0]) / 2.0, (s[0][1] + s[1][1]) / 2.0];
        assert!(!(m[0] > 0.3 && m[0] < 0.7 && m[1] > 0.3 && m[1] < 0.7));
    }
}

#[test]
fn faces_in_the_cut_plane_are_beyond_it() {
    // Cut exactly at the wall top (z = 4): the wall is not cut, its top is drawn beyond; the
    // column (1..4) likewise. Cut exactly at the wall bottom (z = 1): both are cut.
    let b = sample();
    let model = Model::compile(&b.0);
    let d = draw(&b.0, &model, &View::parse(&b.0, "plan:L1@3").unwrap());
    assert!(d.items.iter().all(|i| i.layer != Layer::Cut));
    assert!(d.items.iter().any(|i| i.layer == Layer::Projection && i.entity == "W"));
    let d = draw(&b.0, &model, &View::parse(&b.0, "plan:L1@0").unwrap());
    let mut cut: Vec<(&str, f64)> = d
        .items
        .iter()
        .filter_map(|i| match (&i.layer, &i.shape) {
            (Layer::Cut, Shape::Region(r)) => Some((i.entity.as_str(), area(r))),
            _ => None,
        })
        .collect();
    cut.sort_by(|a, b| a.0.cmp(b.0));
    assert_eq!(cut.len(), 2, "{cut:?}");
    assert!((cut[0].1 - 0.12).abs() < 1e-5 && (cut[1].1 - 0.8).abs() < 1e-5, "{cut:?}");
    // A section along the wall's face looking into it cuts the wall's face (it is beyond the
    // plane, touching): it is not cut, and it is visible.
    let d = draw(&b.0, &model, &View::parse(&b.0, "section:-1,-0.1,9,-0.1").unwrap());
    assert!(d.items.iter().all(|i| !(i.layer == Layer::Cut && i.entity == "W")));
    assert!(d.items.iter().any(|i| i.layer == Layer::Projection && i.entity == "W"));
}

#[test]
fn viewspec_bounded_depth_discipline_overhead_and_per_layer_hatches() {
    let mut b = B(Document::new());
    b.add("L0", "Level", &[("elevation", n(0.0))]);
    b.add("L1", "Level", &[("elevation", n(3.0))]);
    b.add("M_BRICK", "Material", &[("name", Value::Text("brick".into())), ("hatch_pattern", Value::Text("brick".into()))]);
    b.add("M_INS", "Material", &[("name", Value::Text("insulation".into())), ("hatch_pattern", Value::Text("insulation".into()))]);
    b.add("M_CONC", "Material", &[("name", Value::Text("concrete".into())), ("hatch_pattern", Value::Text("concrete".into()))]);
    b.add("WT", "WallType", &[
        ("layer_thickness", Value::List(vec![n(0.1), n(0.12), n(0.15)])),
        ("layer_material", Value::List(vec![r("M_BRICK"), r("M_INS"), r("M_CONC")])),
    ]);
    b.add("W0", "Wall", &[
        ("level", r("L0")), ("type", r("WT")),
        ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0)),
    ]);
    b.add("W0_INT", "Wall", &[
        ("level", r("L0")), ("type", r("WT")),
        ("x1", n(1.0)), ("y1", n(3.0)), ("x2", n(5.0)), ("y2", n(3.0)), ("height", n(2.5)),
    ]);
    b.add("W1", "Wall", &[
        ("level", r("L1")), ("type", r("WT")),
        ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0)),
    ]);
    b.add("COL0", "Column", &[
        ("x", n(3.0)), ("y", n(1.5)), ("base", r("L0")), ("top", r("L1")),
        ("section_b", n(0.4)), ("section_h", n(0.4)),
    ]);
    let model = Model::compile(&b.0);

    // 1. Bounded upper-floor plan: zero downstairs bleed-through.
    let v_l1 = ViewSpec::parse(&b.0, "plan:L1@1.2").unwrap();
    let d_l1 = draw(&b.0, &model, &v_l1);
    assert!(d_l1.items.iter().all(|i| i.entity != "W0" && i.entity != "W0_INT" && i.entity != "COL0"));
    assert!(d_l1.items.iter().any(|i| i.entity == "W1" && i.layer == Layer::Cut));

    // 2. Per-layer wall hatches: 3-layer wall W1 produces 3 HatchRegions with 3 distinct patterns.
    let w1_hatches: Vec<&str> = d_l1.hatch_regions.iter().filter(|h| h.entity == "W1").map(|h| h.pattern.as_str()).collect();
    assert_eq!(w1_hatches, ["brick", "insulation", "concrete"]);

    // 3. Underlay on upper-floor plan draws downstairs geometry on HIDDEN.
    let v_under = ViewSpec::parse(&b.0, "plan:L1@1.2;underlay=L0").unwrap();
    let d_under = draw(&b.0, &model, &v_under);
    assert!(d_under.items.iter().any(|i| i.layer == Layer::Hidden && i.entity == "W0_INT"));

    // 4. Overhead on lower-floor plan draws upper-floor W1 on HIDDEN.
    let v_over = ViewSpec::parse(&b.0, "plan:L0@1.2;overhead=on").unwrap();
    let d_over = draw(&b.0, &model, &v_over);
    assert!(d_over.items.iter().any(|i| i.layer == Layer::Hidden && i.entity == "W1"));

    // 5. Discipline filter excludes structural COL0 when discipline=arch, and struct elevation defaults hidden=on.
    let v_arch = ViewSpec::parse(&b.0, "plan:L0@1.2;discipline=arch").unwrap();
    let d_arch = draw(&b.0, &model, &v_arch);
    assert!(d_arch.items.iter().all(|i| i.entity != "COL0"));
    let v_struct_elev = ViewSpec::parse(&b.0, "elevation:s;discipline=struct").unwrap();
    assert!(v_struct_elev.effective_hidden());
    let v_arch_elev = ViewSpec::parse(&b.0, "elevation:s").unwrap();
    assert!(!v_arch_elev.effective_hidden());

    // 6. Section depth clipping excludes W0_INT at y=3.0 when depth=1.5 from y=-0.5.
    let v_sec = ViewSpec::parse(&b.0, "section:-1,-0.5,7,-0.5;depth=1.5").unwrap();
    let d_sec = draw(&b.0, &model, &v_sec);
    assert!(d_sec.items.iter().all(|i| i.entity != "W0_INT"));
    assert!(d_sec.items.iter().any(|i| i.entity == "W0"));
}

#[test]
fn t112_vector_ir_symbology_plan_repr_slab_opening_room_area_and_chain_dims() {
    let mut b = B(Document::new());
    let list = |xs: &[f64]| Value::List(xs.iter().map(|&x| n(x)).collect());
    b.add("S0", "Site", &[("name", Value::Text("Plot".into())), ("display_units", Value::Text("mm".into()))]);
    b.add("L0", "Level", &[("elevation", n(0.0))]);
    b.add("L1", "Level", &[("elevation", n(3.0))]);
    b.add("MC", "Material", &[("name", Value::Text("concrete".into())), ("hatch_pattern", Value::Text("concrete".into()))]);
    b.add("WT", "WallType", &[("layer_thickness", list(&[0.2])), ("layer_material", Value::List(vec![r("MC")]))]);
    b.add("W_S", "Wall", &[("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(0.0)), ("height", n(3.0))]);
    b.add("W_E", "Wall", &[("level", r("L0")), ("type", r("WT")), ("x1", n(6.0)), ("y1", n(0.0)), ("x2", n(6.0)), ("y2", n(5.0)), ("height", n(3.0))]);
    b.add("W_N", "Wall", &[("level", r("L0")), ("type", r("WT")), ("x1", n(6.0)), ("y1", n(5.0)), ("x2", n(0.0)), ("y2", n(5.0)), ("height", n(3.0))]);
    b.add("W_W", "Wall", &[("level", r("L0")), ("type", r("WT")), ("x1", n(0.0)), ("y1", n(5.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0))]);
    // Slab with a 2 m × 1 m opening inside the room (gross inner area 5.8×4.8 = 27.84 m²; net = 25.84 m²).
    b.add("SL0", "Slab", &[("level", r("L0")), ("boundary", list(&[0.0, 0.0, 6.0, 0.0, 6.0, 5.0, 0.0, 5.0])), ("thickness", n(0.2))]);
    b.add("SO0", "SlabOpening", &[("host", r("SL0")), ("boundary", list(&[1.0, 1.0, 3.0, 1.0, 3.0, 2.0, 1.0, 2.0]))]);
    b.add("D1", "Opening", &[
        ("host", r("W_S")), ("kind", Value::Text("door".into())),
        ("offset", n(1.0)), ("sill", n(0.0)), ("width", n(0.9)), ("height", n(2.1)),
        ("swing", Value::Text("left_in".into())),
    ]);
    b.add("WIN1", "Opening", &[
        ("host", r("W_S")), ("kind", Value::Text("window".into())),
        ("offset", n(3.0)), ("sill", n(0.9)), ("width", n(1.8)), ("height", n(1.2)),
        ("mullions_x", n(2.0)),
    ]);
    b.add("ST", "Stair", &[("base", r("L0")), ("top", r("L1"))]);
    b.add("SF1", "StairFlight", &[
        ("stair", r("ST")), ("x", n(4.5)), ("y", n(1.0)), ("z", n(0.0)),
        ("angle", n(std::f64::consts::FRAC_PI_2)), ("width", n(1.0)), ("riser_count", n(8.0)), ("tread", n(0.28)),
    ]);
    // Catalogue fixture with plan_symbol (PlanRepr::Symbolic2D suppresses 3D projection in plan).
    b.add("PROD_BASIN", "Product", &[
        ("catalog", Value::Text("cat".into())),
        ("sku", Value::Text("B1".into())),
        ("category", Value::Text("sanitary".into())),
        ("name", Value::Text("Basin".into())),
        ("size", list(&[0.6, 0.5, 0.8])),
        ("plan_symbol", Value::Text(r#"[{"kind":"rect","x":-0.3,"y":-0.25,"width":0.6,"height":0.5},{"kind":"circle","cx":0,"cy":0,"r":0.06}]"#.into())),
    ]);
    b.add("F1", "Furniture", &[
        ("level", r("L0")), ("x", n(1.0)), ("y", n(3.5)), ("angle", n(0.0)), ("product", r("PROD_BASIN")),
    ]);
    b.add("SP1", "Space", &[("level", r("L0")), ("x", n(2.0)), ("y", n(3.0)), ("name", Value::Text("Living Room".into()))]);
    b.add("G_A", "Grid", &[("label", Value::Text("A".into())), ("x1", n(0.0)), ("y1", n(-1.5)), ("x2", n(0.0)), ("y2", n(6.5))]);
    b.add("SC1", "Scene", &[("name", Value::Text("A-A".into())), ("view", Value::Text("section:-1,2.5,7,2.5".into()))]);
    b.add("P1", "Point", &[("x", n(0.0)), ("y", n(0.0))]);
    b.add("P2", "Point", &[("x", n(2.0)), ("y", n(0.0))]);
    b.add("P3", "Point", &[("x", n(6.0)), ("y", n(0.0))]);
    b.add("DIM_CH", "Dimension", &[
        ("view", Value::Text("plan:L0@1.2".into())),
        ("offset", n(-0.8)),
        ("chain", Value::List(vec![r("P1"), r("P2"), r("P3")])),
    ]);

    let model = Model::compile(&b.0);
    let vp = ViewSpec::parse(&b.0, "plan:L0@1.2").unwrap();
    let d = draw(&b.0, &model, &vp);

    // 1. PlanRepr::Symbolic2D: F1 has a crisp 2D symbol on SYMBOL and NO 3D CUT/PROJECTION lines.
    assert!(d.items.iter().any(|i| i.entity == "F1" && i.layer == Layer::Symbol));
    assert!(d.items.iter().all(|i| !(i.entity == "F1" && matches!(i.layer, Layer::Cut | Layer::Projection))));

    // 2. Door swing arc on SYMBOL (3D door leaf suppressed).
    let door_has_arc = d.items.iter().any(|i| {
        i.entity == "D1"
            && i.layer == Layer::Symbol
            && matches!(&i.shape, Shape::Symbol { primitives, .. } if primitives.iter().any(|p| matches!(p, SymbolPrim::Arc { .. })))
    });
    assert!(door_has_arc, "door D1 should emit a 90° swing arc on SYMBOL");
    assert!(d.items.iter().all(|i| !(i.entity == "D1" && matches!(i.layer, Layer::Cut | Layer::Projection))));

    // 3. Window mullions + glazing on SYMBOL.
    assert!(d.items.iter().any(|i| i.entity == "WIN1" && i.layer == Layer::Symbol));

    // 4. Stair symbol + UP label + dashed overhead treads on HIDDEN.
    assert!(d.items.iter().any(|i| i.entity == "SF1" && i.layer == Layer::Symbol));
    assert!(d.items.iter().any(|i| i.entity == "SF1" && i.layer == Layer::Hidden));
    assert!(d.items.iter().any(|i| {
        i.entity == "SF1" && i.layer == Layer::Annotation && matches!(&i.shape, Shape::Text { text, .. } if text == "UP")
    }));

    // 5. Space room tag subtracts SlabOpening (27.84 - 2.0 = 25.84 -> "25.8 m²").
    let space_texts: Vec<&str> = d
        .items
        .iter()
        .filter(|i| i.entity == "SP1" && i.layer == Layer::Annotation)
        .filter_map(|i| match &i.shape {
            Shape::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(space_texts.contains(&"Living Room"), "{space_texts:?}");
    assert!(space_texts.contains(&"25.8 m\u{00b2}"), "expected SlabOpening-subtracted 25.8 m², got {space_texts:?}");

    // 6. Grid on GRID layer + section callout on ANNOTATION.
    assert!(d.items.iter().any(|i| i.entity == "G_A" && i.layer == Layer::Grid));
    assert!(d.items.iter().any(|i| i.entity == "SC1" && i.layer == Layer::Annotation));

    // 7. Chain offset dimension emits two offset segments (2000 and 4000) shifted to y = -0.8 (clear of wall at y = 0).
    let chain_dims: Vec<(f64, &str)> = d
        .items
        .iter()
        .filter(|i| i.entity == "DIM_CH" && i.layer == Layer::Dimension)
        .filter_map(|i| match &i.shape {
            Shape::OffsetDimension { offset, text, .. } => Some((*offset, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(chain_dims, [(-0.8, "2000"), (-0.8, "4000")]);

    // 8. Vector IR JSON serialization contains layers, arcs, fills, Unicode m², dimensions, symbols.
    let ir_json = d.to_ir_json();
    assert!(ir_json.contains("\"layers\":[") && ir_json.contains("\"GRID\"") && ir_json.contains("\"SYMBOL\""));
    assert!(ir_json.contains("\"type\":\"arc\"") && ir_json.contains("\"kind\":\"fill\"") && ir_json.contains("\"kind\":\"dimension\""));
    assert!(ir_json.contains("Living Room") && ir_json.contains("25.8 m\u{00b2}"));

    // 9. Elevation emits Level datum markers (+0.00, +3.00) and perpendicular Grid G_A.
    let ve = ViewSpec::parse(&b.0, "elevation:s").unwrap();
    let de = draw(&b.0, &model, &ve);
    let esvg = svg::to_svg(&de);
    assert!(esvg.contains("L0 +0.00") && esvg.contains("L1 +3.00"), "{esvg}");
    assert!(de.items.iter().any(|i| i.entity == "G_A" && i.layer == Layer::Grid));

    // 10. Display unit formatters (mm, m, ft-in).
    assert_eq!(format_length(2.5, "mm"), "2500");
    assert_eq!(format_length(2.5, "m"), "2.50 m");
    assert_eq!(format_length(3.048, "ft-in"), "10'-0\"");
    assert_eq!(format_area(10.0, "mm"), "10.0 m\u{00b2}");
    assert_eq!(format_area(10.0, "ft-in"), "108 ft\u{00b2}");
    assert_eq!(format_elevation(0.0, "mm"), "+0.00");
    assert_eq!(format_elevation(3.0, "mm"), "+3.00");
    assert_eq!(format_elevation(-1.5, "mm"), "-1.50");
}

#[test]
fn t241_ft_in_fractions_detail_crop_iso129_vertical_dedup_and_small_room() {
    // 1. ft-in Unicode vulgar fractions (1/8" precision).
    assert_eq!(format_length(0.0, "ft-in"), "0'-0\"");
    assert_eq!(format_length(150.5 * 0.0254, "ft-in"), "12'-6\u{00bd}\"");
    assert_eq!(format_length(1.125 * 0.0254, "ft-in"), "0'-1\u{215b}\"");
    assert_eq!(format_length(1.25 * 0.0254, "ft-in"), "0'-1\u{00bc}\"");
    assert_eq!(format_length(1.375 * 0.0254, "ft-in"), "0'-1\u{215c}\"");
    assert_eq!(format_length(1.625 * 0.0254, "ft-in"), "0'-1\u{215d}\"");
    assert_eq!(format_length(1.75 * 0.0254, "ft-in"), "0'-1\u{00be}\"");
    assert_eq!(format_length(1.875 * 0.0254, "ft-in"), "0'-1\u{215e}\"");
    assert_eq!(format_length(-27.375 * 0.0254, "ft-in"), "-2'-3\u{215c}\"");
    assert_eq!(format_length(35.99 * 0.0254, "ft-in"), "3'-0\"");
    assert_eq!(format_length(-0.0005, "ft-in"), "0'-0\"");

    // 2. detail:<view>@x,y,w,h parsing + rejection of invalid/nested crops.
    let mut b = B(Document::new());
    b.add("S0", "Site", &[("name", Value::Text("S".into())), ("display_units", Value::Text("mm".into()))]);
    b.add("L0", "Level", &[("elevation", n(0.0))]);
    b.add("L1", "Level", &[("elevation", n(3.0))]);
    b.add("L2", "Level", &[("elevation", n(6.0))]);
    b.add("MC", "Material", &[("name", Value::Text("concrete".into()))]);
    b.add("WT", "WallType", &[("layer_thickness", Value::List(vec![n(0.2)])), ("layer_material", Value::List(vec![r("MC")]))]);
    b.add("W_S", "Wall", &[("level", r("L0")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT"))]);
    b.add("W_E", "Wall", &[("level", r("L0")), ("x1", n(8.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(5.0)), ("height", n(3.0)), ("type", r("WT"))]);
    b.add("W_N", "Wall", &[("level", r("L0")), ("x1", n(8.0)), ("y1", n(5.0)), ("x2", n(0.0)), ("y2", n(5.0)), ("height", n(3.0)), ("type", r("WT"))]);
    b.add("W_W", "Wall", &[("level", r("L0")), ("x1", n(0.0)), ("y1", n(5.0)), ("x2", n(0.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT"))]);
    b.add("W_WC_E", "Wall", &[("level", r("L0")), ("x1", n(1.3)), ("y1", n(0.0)), ("x2", n(1.3)), ("y2", n(1.5)), ("height", n(3.0)), ("type", r("WT"))]);
    b.add("W_WC_N", "Wall", &[("level", r("L0")), ("x1", n(0.0)), ("y1", n(1.5)), ("x2", n(1.3)), ("y2", n(1.5)), ("height", n(3.0)), ("type", r("WT"))]);
    b.add("W1_S", "Wall", &[("level", r("L1")), ("x1", n(0.0)), ("y1", n(0.0)), ("x2", n(8.0)), ("y2", n(0.0)), ("height", n(3.0)), ("type", r("WT"))]);
    b.add("SP_WC", "Space", &[("level", r("L0")), ("x", n(0.65)), ("y", n(0.75)), ("name", Value::Text("WC".into()))]);
    b.add("DM1", "DetailMarker", &[
        ("label", Value::Text("D1".into())),
        ("view", Value::Text("plan:L0@1.2".into())),
        ("x", n(0.0)), ("y", n(-0.2)), ("w", n(2.0)), ("h", n(1.8)),
        ("sheet_ref", Value::Text("A301".into())),
    ]);
    let model = Model::compile(&b.0);

    let dv = ViewSpec::parse(&b.0, "detail:plan:L0@1.2@0,-0.2,2,1.8;scale=20").unwrap();
    assert_eq!(dv.crop, Some([0.0, -0.2, 2.0, 1.8]));
    assert_eq!(dv.scale_denom, Some(20.0));
    assert_eq!(view_bounds(&b.0, &model, &dv), ([0.0, -0.2], [2.0, 1.6]));
    assert!(ViewSpec::parse(&b.0, "detail:elevation:s@0,0,2,2").is_ok());
    assert!(ViewSpec::parse(&b.0, "detail:section:0,0,8,0@0,0,2,2").is_ok());
    assert!(ViewSpec::parse(&b.0, "detail:detail:plan:L0@1.2@0,0,2,2@0,0,1,1").is_err());
    assert!(ViewSpec::parse(&b.0, "detail:plan:L0@1.2@0,0,0,2").is_err());

    // 3. Detail crop drawing & SVG clipPath.
    let dd = draw(&b.0, &model, &dv);
    let dsvg = svg::to_svg(&dd);
    assert!(dsvg.contains("id=\"detail-crop\""));
    assert_eq!(dd.crop, Some([0.0, -0.2, 2.0, 1.8]));
    let df = paper::Frame::of(&dd);
    assert!((df.width - 120.0).abs() < 1e-6 && (df.height - 110.0).abs() < 1e-6);

    // 4. Parent plan renders DetailMarker D1 / A301 and keeps small WC tag inside outer dim bounds.
    let pv = ViewSpec::parse(&b.0, "plan:L0@1.2,auto_dims=on").unwrap();
    let pd = draw(&b.0, &model, &pv);
    let psvg = svg::to_svg(&pd);
    assert!(psvg.contains(">D1<") && psvg.contains(">A301<"));
    assert!(psvg.contains("rotate(-90 "), "expected ISO 129-1 -90 deg vertical plan dims");
    // Check WC tag sits inside model outer dim bounds (+-3.0 m around 0..8, 0..5).
    for it in pd.items.iter().filter(|i| i.entity == "SP_WC" && i.layer == Layer::Annotation) {
        if let Shape::Text { at, .. } = &it.shape {
            assert!(at[0] > -2.5 && at[0] < 10.5 && at[1] > -2.5 && at[1] < 7.5, "WC tag drifted out: {at:?}");
        }
    }

    // 5. Flat 2-storey elevation: ISO 129-1 rotation in IR & SVG, ZERO duplicate vertical spans.
    let ev = ViewSpec::parse(&b.0, "elevation:s,auto_dims=on").unwrap();
    let ed = draw(&b.0, &model, &ev);
    let ir = ed.to_vector_ir();
    let vert_ir_dims: Vec<_> = ir
        .primitives
        .iter()
        .filter_map(|p| match p {
            VectorPrimitive::Dimension { label_rotation: Some(r), .. } if (*r - std::f64::consts::FRAC_PI_2).abs() < 1e-4 => Some(*r),
            _ => None,
        })
        .collect();
    assert!(!vert_ir_dims.is_empty(), "expected +PI/2 label_rotation in VectorDrawing IR");
    let mut seen_spans: Vec<(f64, f64)> = Vec::new();
    for it in ed.items.iter().filter(|i| i.layer == Layer::Dimension) {
        if let Shape::OffsetDimension { a, b, .. } = it.shape {
            if (a[0] - b[0]).abs() < 1e-4 {
                let lo = a[1].min(b[1]);
                let hi = a[1].max(b[1]);
                assert!(
                    !seen_spans.iter().any(|&(sa, sb)| (sa - lo).abs() < 0.02 && (sb - hi).abs() < 0.02),
                    "duplicate vertical span ({lo}, {hi}) in {seen_spans:?}"
                );
                seen_spans.push((lo, hi));
            }
        }
    }
    assert!(!seen_spans.is_empty());
    assert!(svg::to_svg(&ed).contains("rotate(-90 "));
}



