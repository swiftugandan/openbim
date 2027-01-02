use super::*;
use crate::hydraulics::{colebrook, friction_factor};

const WATER: Fluid = Fluid { density: 998.2, viscosity: 1.002e-3 };

fn pipe(a: usize, b: usize, d: f64, length: f64, roughness: f64, k: f64) -> Pipe {
    Pipe { a, b, area: std::f64::consts::PI * d * d / 4.0, dh: d, length, roughness, k }
}

fn source(p: f64) -> Node {
    Node { fixed: Some(p), demand: 0.0 }
}

fn sink(q: f64) -> Node {
    Node { fixed: None, demand: q }
}

#[test]
fn colebrook_satisfies_its_equation_and_matches_a_known_value() {
    for &(re, rr) in &[(2000.0, 0.0), (2600.0, 5e-4), (1e5, 4.5e-4), (1e7, 1e-6), (1e11, 3e-3), (5e4, 0.05)] {
        let (f, _) = colebrook(re, rr);
        let lhs = 1.0 / f.sqrt();
        let rhs = -2.0 * (rr / 3.7 + 2.51 / (re * f.sqrt())).log10();
        assert!((lhs - rhs).abs() <= 1e-13 * lhs, "Re {re} rr {rr}: {lhs} vs {rhs}");
    }
    // Moody chart: smooth pipe at Re 1e5 has f ≈ 0.01799.
    let (f, _) = colebrook(1e5, 0.0);
    assert!((f - 0.017_99).abs() < 5e-5, "{f}");
    // Re·df/dRe against a central difference.
    let (re, rr) = (3e4, 1e-4);
    let h = re * 1e-6;
    let fd = (colebrook(re + h, rr).0 - colebrook(re - h, rr).0) / (2.0 * h) * re;
    assert!((colebrook(re, rr).1 - fd).abs() < 1e-6 * fd.abs(), "{} vs {fd}", colebrook(re, rr).1);
}

#[test]
fn laminar_below_re_2000_and_zero_at_rest() {
    assert_eq!(friction_factor(1999.0, 1e-3).0, 64.0 / 1999.0);
    assert_eq!(friction_factor(2000.0, 1e-3).0, colebrook(2000.0, 1e-3).0);
    assert_eq!(friction_factor(0.0, 1e-3), (0.0, 0.0));
    let st = pipe(0, 1, 0.1, 10.0, 0.0, 1.0).state(&WATER, 0.0);
    assert_eq!((st.velocity, st.reynolds, st.friction_factor, st.dp), (0.0, 0.0, 0.0, 0.0));
}

#[test]
fn single_pipe_matches_the_closed_form() {
    let (d, l, eps, k, q, p0) = (0.1, 100.0, 4.5e-5, 2.5, 0.02, 4e5);
    let net = Network { fluid: WATER, nodes: vec![source(p0), sink(q)], pipes: vec![pipe(0, 1, d, l, eps, k)] };
    for method in [Method::Newton, Method::HardyCross] {
        let sol = solver::solve(&net, method).unwrap();
        let a = std::f64::consts::PI * d * d / 4.0;
        let v = q / a;
        let re = WATER.density * v * d / WATER.viscosity;
        let f = colebrook(re, eps / d).0;
        let dp = (f * l / d + k) * WATER.density * v * v / 2.0;
        assert!((sol.flows[0] - q).abs() < 1e-15, "{method:?}");
        assert!((p0 - sol.pressures[1] - dp).abs() < 1e-9 * dp, "{method:?}: {} vs {dp}", p0 - sol.pressures[1]);
    }
    // Laminar: Hagen-Poiseuille.
    let oil = Fluid { density: 900.0, viscosity: 0.5 };
    let net = Network { fluid: oil, nodes: vec![source(2e5), sink(0.001)], pipes: vec![pipe(1, 0, 0.05, 25.0, 1e-5, 0.0)] };
    let sol = solver::solve(&net, Method::Newton).unwrap();
    let v = 0.001 / (std::f64::consts::PI * 0.05 * 0.05 / 4.0);
    assert!((sol.flows[0] + 0.001).abs() < 1e-15);
    let hp = 32.0 * 0.5 * 25.0 * v / (0.05 * 0.05);
    assert!(((2e5 - sol.pressures[1]) - hp).abs() < 1e-9 * hp);
}

/// A looped network with two sources: Newton and Hardy-Cross agree, continuity and energy hold.
#[test]
fn newton_and_hardy_cross_agree_on_a_looped_two_source_network() {
    // 3x3 grid, sources at opposite corners.
    let mut nodes = Vec::new();
    for i in 0..9 {
        nodes.push(match i {
            0 => source(5e5),
            8 => source(4.2e5),
            _ => sink(0.002 + 0.001 * i as f64),
        });
    }
    let mut pipes = Vec::new();
    let ds = [0.1, 0.15, 0.125, 0.2];
    for r in 0..3 {
        for c in 0..3 {
            let i = r * 3 + c;
            if c < 2 {
                let n = pipes.len();
                pipes.push(if n % 2 == 0 { pipe(i, i + 1, ds[n % 4], 120.0, 4.5e-5, 0.5) } else { pipe(i + 1, i, ds[n % 4], 150.0, 1.5e-4, 0.0) });
            }
            if r < 2 {
                let n = pipes.len();
                pipes.push(pipe(i, i + 3, ds[(n + 1) % 4], 100.0 + 10.0 * n as f64, 1.5e-6, 2.0));
            }
        }
    }
    let net = Network { fluid: WATER, nodes, pipes };
    let a = solver::solve(&net, Method::Newton).unwrap();
    let b = solver::solve(&net, Method::HardyCross).unwrap();
    let qmax = a.flows.iter().fold(0.0f64, |m, q| m.max(q.abs()));
    for (qa, qb) in a.flows.iter().zip(&b.flows) {
        assert!((qa - qb).abs() < 1e-9 * qmax, "{qa} vs {qb}");
    }
    for sol in [&a, &b] {
        for (p, pa) in net.pipes.iter().zip(&sol.flows).map(|(p, q)| (p, *q)) {
            let dp = p.state(&WATER, pa).dp;
            let drop = sol.pressures[p.a] - sol.pressures[p.b];
            assert!((drop - dp).abs() < 1e-7 * 5e5, "{drop} vs {dp}");
        }
        for (i, node) in net.nodes.iter().enumerate() {
            if node.fixed.is_some() {
                assert_eq!(sol.pressures[i], node.fixed.unwrap());
                continue;
            }
            let inflow: f64 = net.pipes.iter().zip(&sol.flows).map(|(p, q)| if p.b == i { *q } else if p.a == i { -*q } else { 0.0 }).sum();
            assert!((inflow - node.demand).abs() < 1e-14, "{inflow} vs {}", node.demand);
        }
    }
}

#[test]
fn a_part_without_a_source_is_an_error() {
    let net = Network {
        fluid: WATER,
        nodes: vec![source(1e5), sink(0.01), sink(0.0), sink(0.01)],
        pipes: vec![pipe(0, 1, 0.1, 10.0, 0.0, 0.0), pipe(2, 3, 0.1, 10.0, 0.0, 0.0)],
    };
    assert_eq!(solver::solve(&net, Method::Newton), Err(SolveError::NoSource(2)));
    // A lone port without demand is fine.
    let net = Network { fluid: WATER, nodes: vec![source(1e5), sink(0.0)], pipes: vec![] };
    assert!(solver::solve(&net, Method::HardyCross).is_ok());
}

#[test]
fn sizing_picks_the_smallest_size_meeting_the_limits() {
    // 0.02 m³/s of water: DN100 has v = 2.55 m/s, DN125 1.63 m/s and a gradient well below 400 Pa/m.
    assert_eq!(recommend_size(Shape::Round { diameter: 0.1 }, 0.02, 4.5e-5, &WATER, Medium::Water), "DN125");
    assert_eq!(recommend_size(Shape::Round { diameter: 0.1 }, 0.0, 4.5e-5, &WATER, Medium::Water), "DN15");
    assert_eq!(recommend_size(Shape::Round { diameter: 0.1 }, 10.0, 4.5e-5, &WATER, Medium::Water), "DN300");
    let air = Fluid { density: 1.2, viscosity: 1.81e-5 };
    let s = recommend_size(Shape::Rect { width: 0.4, height: 0.3 }, 0.4, 1.5e-4, &air, Medium::Air);
    assert!(s.ends_with("x300"), "{s}");
}

#[test]
fn engine_identity_and_method_names() {
    assert_eq!(MepEngine::new().name(), "mep");
    assert_eq!(MepEngine::new().method(), Method::Newton);
    assert_eq!(MepEngine::with_method(Method::HardyCross).method(), Method::HardyCross);
    assert_eq!(Method::parse("hardy-cross"), Some(Method::HardyCross));
    assert_eq!(Method::parse("newton"), Some(Method::Newton));
    assert_eq!(Method::parse("gauss"), None);
}

/// Two sources whose pressure difference lies inside the jump of the friction law at Re 2000: no
/// flow balances it, and both methods say so, naming the pipe.
#[test]
fn a_pipe_pinned_at_the_laminar_turbulent_jump_is_reported() {
    let p = pipe(0, 1, 0.05, 50.0, 4.5e-5, 0.0);
    let q_c = crate::hydraulics::RE_LAMINAR * WATER.viscosity / (WATER.density * p.dh) * p.area;
    let below = p.state(&WATER, q_c * (1.0 - 1e-12)).dp;
    let above = p.state(&WATER, q_c * (1.0 + 1e-12)).dp;
    assert!(above > below * 1.3, "{below} {above}");
    let net = Network { fluid: WATER, nodes: vec![source(1e5 + (below + above) / 2.0), source(1e5)], pipes: vec![p] };
    for method in [Method::Newton, Method::HardyCross] {
        assert_eq!(solver::solve(&net, method), Err(SolveError::Transition(vec![0])), "{method:?}");
    }
    // Just outside the gap both solve.
    for (dp, laminar) in [(below * 0.99, true), (above * 1.01, false)] {
        let net = Network { fluid: WATER, nodes: vec![source(1e5 + dp), source(1e5)], pipes: vec![p] };
        for method in [Method::Newton, Method::HardyCross] {
            let sol = solver::solve(&net, method).unwrap();
            let st = p.state(&WATER, sol.flows[0]);
            assert_eq!(st.reynolds < 2000.0, laminar, "{method:?}");
            assert!((st.dp - dp).abs() < 1e-9 * dp, "{method:?}: {} vs {dp}", st.dp);
        }
    }
}

// ---------------------------------------------------------------------------------- documents

use bim_doc::{Document, Op};

struct Doc(Document);

impl Doc {
    fn new() -> Doc {
        Doc(Document::new())
    }

    fn add(&mut self, name: &str, kind: &str, props: &[(&str, Value)]) -> &mut Doc {
        let id = EntityId::derive(name);
        self.0.apply(Op::Create { id, kind: kind.into() }).unwrap();
        self.0.apply(Op::Set { id, key: "_name".into(), value: Value::Text(name.into()) }).unwrap();
        for (k, v) in props {
            self.0.apply(Op::Set { id, key: (*k).into(), value: v.clone() }).unwrap();
        }
        self
    }

    fn set(&mut self, name: &str, key: &str, value: Value) {
        self.0.apply(Op::Set { id: EntityId::derive(name), key: key.into(), value }).unwrap();
    }

    fn solve(&self) -> Result<Json, EngineError> {
        solve_document(&EngineContext::new(&self.0), Method::Newton)
    }
}

fn n(x: f64) -> Value {
    Value::Num(x)
}

fn t(s: &str) -> Value {
    Value::Text(s.into())
}

fn r(name: &str) -> Value {
    Value::Ref(EntityId::derive(name))
}

fn nl(xs: &[f64]) -> Value {
    Value::List(xs.iter().map(|&x| Value::Num(x)).collect())
}

fn rl(names: &[&str]) -> Value {
    Value::List(names.iter().map(|&x| r(x)).collect())
}

/// A water system `W`, ports `s` (source, 3 bar) and `k` (sink, 3 l/s) 30 m apart and a DN50 pipe.
fn pipe_doc() -> Doc {
    let mut d = Doc::new();
    d.add("W", "MepSystem", &[("name", t("W")), ("medium", t("water")), ("density", n(998.2)), ("viscosity", n(1.002e-3))]);
    d.add("s", "Port", &[("system", r("W")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(0.0)), ("kind", t("source")), ("pressure", n(3e5))]);
    d.add("k", "Port", &[("system", r("W")), ("x", n(30.0)), ("y", n(0.0)), ("z", n(0.0)), ("kind", t("sink")), ("flow", n(0.003))]);
    d.add("p", "Segment", &[("from", r("s")), ("to", r("k")), ("shape", t("round")), ("diameter", n(0.05)), ("roughness", n(0.0))]);
    d
}

fn power_doc() -> Doc {
    let mut d = Doc::new();
    d.add("PWR", "MepSystem", &[("name", t("power")), ("medium", t("water")), ("density", n(1000.0)), ("viscosity", n(1e-3))]);
    for (i, x, y) in [(1, 5.0, 0.0), (2, 10.0, 0.0), (3, 15.0, 0.0), (5, 6.0, 8.0)] {
        d.add(&format!("e{i}"), "Port", &[("system", r("PWR")), ("x", n(x)), ("y", n(y)), ("z", n(0.0)), ("kind", t("junction"))]);
    }
    d.add("L0", "Level", &[("elevation", n(0.0))]);
    d.add("PB0", "Panelboard", &[("system", r("PWR")), ("level", r("L0")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(1.5)), ("voltage", n(230.0)), ("max_amps", n(100.0))]);
    d.add("PB4", "Panelboard", &[("system", r("PWR")), ("level", r("L0")), ("x", n(0.0)), ("y", n(8.0)), ("z", n(1.5)), ("voltage", n(120.0)), ("max_amps", n(100.0))]);
    d.add("C1", "Circuit", &[
        ("panel", r("PB0")), ("voltage", n(230.0)), ("loads", rl(&["e1", "e2", "e3"])), ("load_watts", nl(&[1000.0, 2000.0, 1500.0])),
        ("conductor_area", n(2.5e-6)), ("resistivity", n(1.72e-8)), ("length", n(30.0)),
    ]);
    d.add("C2", "Circuit", &[
        ("panel", r("PB4")), ("voltage", n(120.0)), ("loads", rl(&["e5"])), ("load_watts", nl(&[3680.0])),
        ("conductor_area", n(6e-6)), ("resistivity", n(2.82e-8)), ("length", n(18.5)),
    ]);
    d
}

fn as_f64(v: &Json) -> f64 {
    v.as_f64().unwrap()
}

#[test]
fn circuit_formulas_are_the_closed_forms() {
    let c = circuits::circuit(&[1000.0, 2000.0, 1500.0], 230.0, 2.5e-6, 1.72e-8, 30.0);
    assert_eq!(c.current, 4500.0 / 230.0);
    assert_eq!(c.voltage_drop, c.current * 2.0 * 1.72e-8 * 30.0 / 2.5e-6);
    assert_eq!(c.voltage_drop_pct, 100.0 * c.voltage_drop / 230.0);
    // 19.565 A through 2 · 30 m of copper at 2.5 mm²: 8.07 V, 3.5 % of 230 V.
    assert!((c.current - 19.565_217).abs() < 1e-6 && (c.voltage_drop - 8.0765).abs() < 1e-3 && (c.voltage_drop_pct - 3.5115).abs() < 1e-3);
    // No loads, no current; a lossless conductor drops nothing.
    let none = circuits::circuit(&[], 230.0, 1e-6, 1.7e-8, 10.0);
    assert_eq!((none.current, none.voltage_drop, none.voltage_drop_pct), (0.0, 0.0, 0.0));
    assert_eq!(circuits::circuit(&[100.0], 100.0, 1e-6, 0.0, 10.0).voltage_drop, 0.0);
}

#[test]
fn circuits_are_reported_by_name_and_their_ports_are_not_a_network() {
    let out = power_doc().solve().unwrap();
    // Ports used only by circuits are not hydraulic nodes; the system without segments is trivial.
    assert_eq!(out["ports"], serde_json::json!([]));
    assert_eq!(out["segments"], serde_json::json!([]));
    assert_eq!(out["continuity_residual"], 0.0);
    let cs = out["circuits"].as_array().unwrap();
    assert_eq!(cs.len(), 2);
    assert_eq!(cs[0].as_object().unwrap().keys().collect::<Vec<_>>(), ["id", "current", "voltage_drop", "voltage_drop_pct"]);
    assert_eq!(cs[0]["id"], "C1");
    assert_eq!(cs[1]["id"], "C2");
    let (i1, i2) = (4500.0 / 230.0, 3680.0 / 120.0);
    assert_eq!(as_f64(&cs[0]["current"]), i1);
    assert_eq!(as_f64(&cs[1]["current"]), i2);
    assert_eq!(as_f64(&cs[0]["voltage_drop"]), i1 * 2.0 * 1.72e-8 * 30.0 / 2.5e-6);
    assert_eq!(as_f64(&cs[1]["voltage_drop"]), i2 * 2.0 * 2.82e-8 * 18.5 / 6e-6);
    assert_eq!(as_f64(&cs[1]["voltage_drop_pct"]), 100.0 * (i2 * 2.0 * 2.82e-8 * 18.5 / 6e-6) / 120.0);
}

#[test]
fn a_circuit_port_without_a_system_is_fine_and_a_hydraulic_port_keeps_its_place() {
    let mut d = pipe_doc();
    // The circuit's ports carry no `system` (and no position) at all.
    d.add("pnl", "Panelboard", &[]);
    d.add("ld", "Port", &[]);
    d.add("C", "Circuit", &[
        ("panel", r("pnl")), ("voltage", n(400.0)), ("loads", rl(&["ld"])), ("load_watts", nl(&[8000.0])),
        ("conductor_area", n(1e-5)), ("resistivity", n(1.7e-8)), ("length", n(100.0)),
    ]);
    let out = d.solve().unwrap();
    assert_eq!(out["circuits"][0]["current"], 20.0);
    let ports: Vec<&str> = out["ports"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ports, ["k", "s"]);
    // A hydraulic port stays hydraulic even when referenced by a circuit's loads.
    d.add("C3", "Circuit", &[
        ("panel", r("pnl")), ("voltage", n(230.0)), ("loads", rl(&["k"])), ("load_watts", nl(&[230.0])),
        ("conductor_area", n(1e-6)), ("resistivity", n(1e-8)), ("length", n(1.0)),
    ]);
    let out = d.solve().unwrap();
    assert_eq!(out["ports"].as_array().unwrap().len(), 2);
    assert_eq!(out["circuits"].as_array().unwrap().len(), 2);
    assert!((as_f64(&out["segments"][0]["flow"]) - 0.003).abs() < 1e-15);
}

#[test]
fn a_system_without_segments_solves_trivially() {
    let mut d = Doc::new();
    d.add("W", "MepSystem", &[("medium", t("water")), ("density", n(998.2)), ("viscosity", n(1.002e-3))]);
    d.add("s", "Port", &[("system", r("W")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(0.0)), ("kind", t("source")), ("pressure", n(2e5))]);
    d.add("k", "Port", &[("system", r("W")), ("x", n(1.0)), ("y", n(0.0)), ("z", n(0.0)), ("kind", t("sink")), ("flow", n(0.5))]);
    let out = d.solve().unwrap();
    let ports = out["ports"].as_array().unwrap();
    assert_eq!((ports[0]["id"].as_str(), as_f64(&ports[0]["pressure"])), (Some("k"), 0.0));
    assert_eq!((ports[1]["id"].as_str(), as_f64(&ports[1]["pressure"])), (Some("s"), 2e5));
    // The sink's demand is not met by anything.
    assert_eq!(out["continuity_residual"], 0.5);
    // Add a segment between a sink and a junction with no source: still invalid input.
    d.add("j", "Port", &[("system", r("W")), ("x", n(2.0)), ("y", n(0.0)), ("z", n(0.0)), ("kind", t("junction"))]);
    d.add("p", "Segment", &[("from", r("k")), ("to", r("j")), ("shape", t("round")), ("diameter", n(0.05)), ("roughness", n(0.0))]);
    assert!(matches!(d.solve(), Err(EngineError::Input(m)) if m.contains("no source")));
}

#[test]
fn no_circuits_gives_an_empty_array() {
    let out = pipe_doc().solve().unwrap();
    assert_eq!(out["circuits"], serde_json::json!([]));
}

#[test]
fn invalid_circuits_are_input_errors() {
    let bad = |edit: &dyn Fn(&mut Doc)| {
        let mut d = power_doc();
        edit(&mut d);
        match d.solve() {
            Err(EngineError::Input(m)) => m,
            other => panic!("expected an input error, got {other:?}"),
        }
    };
    assert!(bad(&|d| d.set("C1", "panel", r("nope"))).contains("missing entity"));
    assert!(bad(&|d| d.set("C1", "panel", r("PWR"))).contains("not a Panelboard"));
    assert!(bad(&|d| d.set("C1", "panel", n(1.0))).contains("Ref to a Panelboard"));
    assert!(bad(&|d| d.set("C1", "loads", rl(&["e1", "PWR"]))).contains("not a Port"));
    assert!(bad(&|d| d.set("C1", "loads", Value::List(vec![n(1.0)]))).contains("list of Refs"));
    assert!(bad(&|d| d.set("C1", "loads", n(1.0))).contains("list of Refs"));
    assert!(bad(&|d| d.set("C1", "load_watts", nl(&[1.0]))).contains("`load_watts` has 1 entries but `loads` has 3"));
    assert!(bad(&|d| d.set("C1", "load_watts", Value::List(vec![n(1.0), t("x"), n(2.0)]))).contains("finite numbers"));
    assert!(bad(&|d| d.set("C1", "voltage", n(0.0))).contains("`voltage` must be positive"));
    assert!(bad(&|d| d.set("C2", "conductor_area", n(0.0))).contains("`conductor_area` must be positive"));
    assert!(bad(&|d| d.set("C2", "resistivity", n(-1e-8))).contains("must not be negative"));
    assert!(bad(&|d| d.set("C2", "length", n(f64::NAN))).contains("finite number"));
    assert!(bad(&|d| d.0.apply(Op::Delete { id: EntityId::derive("e5") }).unwrap()).contains("missing entity"));
}

#[test]
fn electrical_system_skips_hydraulics_and_ignores_missing_fluid_props() {
    let mut d = Doc::new();
    // No density or viscosity on electrical system.
    d.add("EL", "MepSystem", &[("name", t("Power")), ("service", t("electrical")), ("medium", t("electricity"))]);
    d.add("pnl", "Port", &[("system", r("EL")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(1.5)), ("kind", t("source"))]);
    d.add("pb", "Panelboard", &[("system", r("EL")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(1.5)), ("voltage", n(230.0)), ("max_amps", n(100.0))]);
    d.add("l1", "Port", &[("system", r("EL")), ("x", n(5.0)), ("y", n(0.0)), ("z", n(1.2)), ("kind", t("sink"))]);
    d.add("c1", "Segment", &[
        ("from", r("pnl")), ("to", r("l1")), ("shape", t("round")), ("diameter", n(0.025)), ("roughness", n(1.5e-5)),
    ]);
    d.add("C1", "Circuit", &[
        ("panel", r("pb")), ("voltage", n(230.0)), ("loads", rl(&["l1"])), ("load_watts", nl(&[2300.0])),
        ("conductor_area", n(4e-6)), ("resistivity", n(1.72e-8)), ("length", n(10.0)),
    ]);
    let out = d.solve().unwrap();
    assert_eq!(out["segments"], serde_json::json!([]));
    assert_eq!(out["ports"], serde_json::json!([]));
    assert_eq!(out["continuity_residual"], 0.0);
    assert_eq!(out["circuits"][0]["current"], 10.0);

    // Cross-system segment between electricity and water must still error.
    d.add("W", "MepSystem", &[("medium", t("water")), ("density", n(998.2)), ("viscosity", n(1e-3))]);
    d.add("ws", "Port", &[("system", r("W")), ("x", n(1.0)), ("y", n(1.0)), ("z", n(0.0)), ("kind", t("source")), ("pressure", n(2e5))]);
    d.add("bad", "Segment", &[
        ("from", r("pnl")), ("to", r("ws")), ("shape", t("round")), ("diameter", n(0.025)), ("roughness", n(1.5e-5)),
    ]);
    assert!(matches!(d.solve(), Err(EngineError::Input(m)) if m.contains("different systems")));
}

#[test]
fn pure_router_synthesizes_tree_dry_run_and_solves_cleanly() {
    let mut d = Doc::new();
    d.add("L0", "Level", &[("elevation", n(0.0))]);
    d.add("L1", "Level", &[("elevation", n(3.0))]);
    d.add("MC", "Material", &[("name", t("Concrete"))]);
    d.add("COL", "Column", &[
        ("x", n(2.0)), ("y", n(0.0)), ("base", r("L0")), ("top", r("L1")),
        ("section_b", n(0.4)), ("section_h", n(0.4)), ("material", r("MC")),
    ]);
    d.add("CW", "MepSystem", &[
        ("name", t("CW")), ("service", t("cold_water")), ("medium", t("water")),
        ("density", n(998.2)), ("viscosity", n(1.002e-3)),
    ]);
    d.add("src", "Port", &[
        ("system", r("CW")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(0.8)),
        ("kind", t("source")), ("pressure", n(300_000.0)),
    ]);
    d.add("s1", "Port", &[
        ("system", r("CW")), ("x", n(4.0)), ("y", n(0.0)), ("z", n(0.8)),
        ("kind", t("sink")), ("flow", n(0.0003)),
    ]);
    d.add("s2", "Port", &[
        ("system", r("CW")), ("x", n(4.0)), ("y", n(3.0)), ("z", n(3.8)),
        ("kind", t("sink")), ("flow", n(0.0002)),
    ]);

    let dry = route::route_document(&d.0, "CW", route::RouteOptions { chase: None, riser: Some([0.0, 0.0]), dry_run: true }).unwrap();
    assert!(!dry.output.synthesized_segments.is_empty());
    assert!(dry.ops.is_empty());

    let plan = route::route_document(&d.0, "CW", route::RouteOptions { chase: None, riser: Some([0.0, 0.0]), dry_run: false }).unwrap();
    assert!(!plan.output.synthesized_segments.is_empty());
    assert_eq!(plan.output.total_clashes, 0);
    for op in plan.ops {
        d.0.apply(op).unwrap();
    }

    // Re-running routes existing segments without duplicating entities.
    let second = route::route_document(&d.0, "CW", route::RouteOptions { chase: None, riser: Some([0.0, 0.0]), dry_run: false }).unwrap();
    assert!(second.output.synthesized_segments.is_empty());
    assert_eq!(second.output.routed.len(), plan.output.synthesized_segments.len());

    // Hydraulic solve succeeds with zero continuity residual and positive sink pressures.
    let sol = d.solve().unwrap();
    assert!(sol["continuity_residual"].as_f64().unwrap() < 1e-10);
    for p in sol["ports"].as_array().unwrap() {
        assert!(p["pressure"].as_f64().unwrap() > 0.0, "port pressure must be positive: {p}");
    }
}

#[test]
fn fittings_k_library_and_combined_minor_loss() {
    use crate::hydraulics::{fitting_k, fittings_k};
    assert_eq!(fitting_k("elbow_90"), Some(0.9));
    assert_eq!(fitting_k("elbow_90_lr"), Some(0.6));
    assert_eq!(fitting_k("elbow_90_sr"), Some(1.1));
    assert_eq!(fitting_k("elbow_45"), Some(0.4));
    assert_eq!(fitting_k("tee_through"), Some(0.6));
    assert_eq!(fitting_k("tee_branch"), Some(1.8));
    assert_eq!(fitting_k("gate_valve"), Some(0.2));
    assert_eq!(fitting_k("ball_valve"), Some(0.05));
    assert_eq!(fitting_k("globe_valve"), Some(10.0));
    assert_eq!(fitting_k("check_valve"), Some(2.5));
    assert_eq!(fitting_k("reducer"), Some(0.5));
    assert_eq!(fitting_k("expander"), Some(1.0));
    assert_eq!(fitting_k("entrance"), Some(0.5));
    assert_eq!(fitting_k("exit"), Some(1.0));
    // Case/dash/space normalization.
    assert_eq!(fitting_k("  Elbow-90 LR "), Some(0.6));
    assert_eq!(fitting_k("nonexistent_gadget"), None);
    assert_eq!(
        fittings_k(&["gate_valve".into(), "elbow_90_lr".into(), "tee_branch".into()]).unwrap(),
        0.2 + 0.6 + 1.8
    );
    assert_eq!(fittings_k(&["bad_fit".into()]), Err("bad_fit".into()));

    // Verify Segment combines minor_k + waypoint elbow K + fittings K accurately.
    let mut d = Doc::new();
    d.add("W", "MepSystem", &[("medium", t("water")), ("density", n(998.2)), ("viscosity", n(1.002e-3))]);
    d.add("s", "Port", &[("system", r("W")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(0.0)), ("kind", t("source")), ("pressure", n(4e5))]);
    d.add("k", "Port", &[("system", r("W")), ("x", n(10.0)), ("y", n(10.0)), ("z", n(0.0)), ("kind", t("sink")), ("flow", n(0.01))]);
    d.add("seg", "Segment", &[
        ("from", r("s")), ("to", r("k")), ("shape", t("round")), ("diameter", n(0.1)), ("roughness", n(4.5e-5)),
        ("minor_k", n(0.5)),
        ("waypoints", nl(&[10.0, 0.0, 0.0])), // one 90° bend (K=0.9)
        ("fittings", Value::List(vec![t("gate_valve"), t("check_valve"), t("tee_branch")])), // 0.2 + 2.5 + 1.8 = 4.5
    ]);
    let out = d.solve().unwrap();
    let seg = &out["segments"][0];
    let total_k = 0.5 + 0.9 + 0.2 + 2.5 + 1.8;
    let d_m = 0.1;
    let a = std::f64::consts::PI * d_m * d_m / 4.0;
    let v = 0.01 / a;
    let re = 998.2 * v * d_m / 1.002e-3;
    let f = colebrook(re, 4.5e-5 / d_m).0;
    let want_dp = (f * 20.0 / d_m + total_k) * 998.2 * v * v / 2.0;
    assert!((as_f64(&seg["dp"]) - want_dp).abs() < 1e-9 * want_dp, "{} vs {want_dp}", seg["dp"]);
    assert_eq!(seg["slope"], Json::Null);
    assert_eq!(seg["invert_ok"], Json::Bool(true));

    // Unknown fitting name must be rejected in strict mode.
    d.set("seg", "fittings", Value::List(vec![t("mystery_valve")]));
    assert!(matches!(d.solve(), Err(EngineError::Input(m)) if m.contains("unknown fitting")));
}

#[test]
fn drainage_slope_and_invert_verification() {
    let mut d = Doc::new();
    d.add("DR", "MepSystem", &[
        ("service", t("drainage")), ("medium", t("water")), ("density", n(1000.0)), ("viscosity", n(0.001)),
    ]);
    d.add("p0", "Port", &[("system", r("DR")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(1.0)), ("kind", t("source")), ("pressure", n(101325.0))]);
    // Proper 2% fall (0.20 / 10.0 = 0.02 >= 0.0125)
    d.add("p_ok", "Port", &[("system", r("DR")), ("x", n(10.0)), ("y", n(0.0)), ("z", n(0.8)), ("kind", t("sink")), ("flow", n(0.001))]);
    // Flat run (0.0 < 0.0125)
    d.add("p_flat", "Port", &[("system", r("DR")), ("x", n(10.0)), ("y", n(1.0)), ("z", n(1.0)), ("kind", t("sink")), ("flow", n(0.001))]);
    // Uphill run (-0.10 / 10.0 = -0.01 < 0.0125)
    d.add("p_up", "Port", &[("system", r("DR")), ("x", n(10.0)), ("y", n(2.0)), ("z", n(1.1)), ("kind", t("sink")), ("flow", n(0.001))]);
    // Flat ports with explicit valid inverts (0.20 / 10.0 = 0.02 >= 0.0125)
    d.add("p_inv_ok", "Port", &[("system", r("DR")), ("x", n(10.0)), ("y", n(3.0)), ("z", n(1.0)), ("kind", t("sink")), ("flow", n(0.001))]);
    // Waypoint backfall/trap even though endpoints drop 0.20 m
    d.add("p_trap", "Port", &[("system", r("DR")), ("x", n(10.0)), ("y", n(4.0)), ("z", n(0.8)), ("kind", t("sink")), ("flow", n(0.001))]);
    // Custom slope threshold 0.03 where actual is 0.02 -> fail
    d.add("p_cust", "Port", &[("system", r("DR")), ("x", n(10.0)), ("y", n(5.0)), ("z", n(0.8)), ("kind", t("sink")), ("flow", n(0.001))]);

    d.add("s_ok", "Segment", &[("from", r("p0")), ("to", r("p_ok")), ("shape", t("round")), ("diameter", n(0.1)), ("roughness", n(1.5e-4))]);
    d.add("s_flat", "Segment", &[("from", r("p0")), ("to", r("p_flat")), ("shape", t("round")), ("diameter", n(0.1)), ("roughness", n(1.5e-4))]);
    d.add("s_up", "Segment", &[("from", r("p0")), ("to", r("p_up")), ("shape", t("round")), ("diameter", n(0.1)), ("roughness", n(1.5e-4))]);
    d.add("s_inv_ok", "Segment", &[
        ("from", r("p0")), ("to", r("p_inv_ok")), ("shape", t("round")), ("diameter", n(0.1)), ("roughness", n(1.5e-4)),
        ("invert_start", n(0.95)), ("invert_end", n(0.75)),
    ]);
    d.add("s_trap", "Segment", &[
        ("from", r("p0")), ("to", r("p_trap")), ("shape", t("round")), ("diameter", n(0.1)), ("roughness", n(1.5e-4)),
        ("waypoints", nl(&[5.0, 4.0, 1.15])),
    ]);
    d.add("s_cust", "Segment", &[
        ("from", r("p0")), ("to", r("p_cust")), ("shape", t("round")), ("diameter", n(0.1)), ("roughness", n(1.5e-4)),
        ("slope", n(0.03)),
    ]);

    let out = d.solve().unwrap();
    let by_id: HashMap<&str, &Json> = out["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s))
        .collect();

    assert!((as_f64(&by_id["s_ok"]["slope"]) - 0.02).abs() < 1e-9);
    assert_eq!(by_id["s_ok"]["invert_ok"], Json::Bool(true));

    assert!(as_f64(&by_id["s_flat"]["slope"]).abs() < 1e-9);
    assert_eq!(by_id["s_flat"]["invert_ok"], Json::Bool(false));

    assert!(as_f64(&by_id["s_up"]["slope"]) < 0.0);
    assert_eq!(by_id["s_up"]["invert_ok"], Json::Bool(false));

    let inv_hl = (10.0_f64).hypot(3.0);
    assert!((as_f64(&by_id["s_inv_ok"]["slope"]) - (0.20 / inv_hl)).abs() < 1e-9);
    assert_eq!(by_id["s_inv_ok"]["invert_ok"], Json::Bool(true));

    assert_eq!(by_id["s_trap"]["invert_ok"], Json::Bool(false));
    assert_eq!(by_id["s_cust"]["invert_ok"], Json::Bool(false));
}

#[test]
fn panelboard_schedule_1ph_3ph_breakers_and_overload() {
    use crate::circuits::next_standard_breaker;
    assert_eq!(next_standard_breaker(0.0), 6);
    assert_eq!(next_standard_breaker(6.0), 6);
    assert_eq!(next_standard_breaker(6.1), 10);
    assert_eq!(next_standard_breaker(19.5), 20);
    assert_eq!(next_standard_breaker(250.0), 250);
    assert_eq!(next_standard_breaker(631.0), 800);
    assert_eq!(next_standard_breaker(1200.0), 800);

    let mut d = Doc::new();
    d.add("L0", "Level", &[("elevation", n(0.0))]);
    d.add("EL", "MepSystem", &[("service", t("electrical")), ("medium", t("electricity"))]);
    d.add("ld1", "Port", &[("system", r("EL")), ("kind", t("sink"))]);
    d.add("ld2", "Port", &[("system", r("EL")), ("kind", t("sink"))]);
    // 1-phase panel, default demand_factor (0.8), connected = 4500 + 2500 = 7000 W, demand = 5600 W, I = 5600/230 = 24.3478 A -> 25 A breaker
    d.add("PB1", "Panelboard", &[
        ("system", r("EL")), ("level", r("L0")), ("x", n(0.0)), ("y", n(0.0)), ("z", n(1.5)),
        ("voltage", n(230.0)), ("max_amps", n(63.0)),
    ]);
    // 3-phase overloaded panel: demand_factor 0.9, connected = 30000 W, demand = 27000 W, I = 27000/(sqrt(3)*400) = 38.9711 A -> 40 A breaker, max 32 A -> util = 1.2178
    d.add("PB3", "Panelboard", &[
        ("system", r("EL")), ("level", r("L0")), ("x", n(1.0)), ("y", n(0.0)), ("z", n(1.5)),
        ("voltage", n(400.0)), ("max_amps", n(32.0)), ("demand_factor", n(0.9)), ("phases", n(3.0)),
    ]);
    d.add("C1a", "Circuit", &[
        ("panel", r("PB1")), ("voltage", n(230.0)), ("loads", rl(&["ld1"])), ("load_watts", nl(&[4500.0])),
        ("conductor_area", n(4e-6)), ("resistivity", n(1.72e-8)), ("length", n(10.0)),
    ]);
    d.add("C1b", "Circuit", &[
        ("panel", r("PB1")), ("voltage", n(230.0)), ("loads", rl(&["ld2"])), ("load_watts", nl(&[2500.0])),
        ("conductor_area", n(4e-6)), ("resistivity", n(1.72e-8)), ("length", n(10.0)),
    ]);
    d.add("C3", "Circuit", &[
        ("panel", r("PB3")), ("voltage", n(400.0)), ("loads", rl(&["ld1", "ld2"])), ("load_watts", nl(&[18000.0, 12000.0])),
        ("conductor_area", n(1e-5)), ("resistivity", n(1.72e-8)), ("length", n(15.0)),
    ]);

    let out = d.solve().unwrap();
    let pbs: HashMap<&str, &Json> = out["panelboards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pb| (pb["id"].as_str().unwrap(), pb))
        .collect();
    assert_eq!(
        pbs["PB1"].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["id", "voltage", "connected_watts", "demand_watts", "demand_amps", "max_amps", "breaker_amps", "utilization"]
    );
    assert_eq!(as_f64(&pbs["PB1"]["connected_watts"]), 7000.0);
    assert_eq!(as_f64(&pbs["PB1"]["demand_watts"]), 5600.0);
    assert!((as_f64(&pbs["PB1"]["demand_amps"]) - 5600.0 / 230.0).abs() < 1e-12);
    assert_eq!(pbs["PB1"]["breaker_amps"].as_u64(), Some(25));
    assert!((as_f64(&pbs["PB1"]["utilization"]) - (5600.0 / 230.0) / 63.0).abs() < 1e-12);

    let want_i3 = 27000.0 / (3.0_f64.sqrt() * 400.0);
    assert_eq!(as_f64(&pbs["PB3"]["connected_watts"]), 30000.0);
    assert_eq!(as_f64(&pbs["PB3"]["demand_watts"]), 27000.0);
    assert!((as_f64(&pbs["PB3"]["demand_amps"]) - want_i3).abs() < 1e-12);
    assert_eq!(pbs["PB3"]["breaker_amps"].as_u64(), Some(40));
    assert!(as_f64(&pbs["PB3"]["utilization"]) > 1.0);
    assert!((as_f64(&pbs["PB3"]["utilization"]) - want_i3 / 32.0).abs() < 1e-12);

    // Invalid phases / demand_factor rejected in strict mode.
    d.set("PB3", "phases", n(2.0));
    assert!(matches!(d.solve(), Err(EngineError::Input(m)) if m.contains("phases")));
    d.set("PB3", "phases", n(3.0));
    d.set("PB3", "demand_factor", n(1.5));
    assert!(matches!(d.solve(), Err(EngineError::Input(m)) if m.contains("demand_factor")));
}

#[test]
fn coordinated_route_all_multi_system_zero_clashes_and_drainage_slope() {
    let mut d = Doc::new();
    d.add("L0", "Level", &[("elevation", n(0.0))]);
    d.add("L0_SOF", "Level", &[("elevation", n(2.8))]);
    d.add("L1", "Level", &[("elevation", n(3.0))]);
    d.add("MC", "Material", &[("name", t("Concrete"))]);
    d.add("S0", "Slab", &[
        ("level", r("L1")), ("boundary", nl(&[0.0, 0.0, 10.0, 0.0, 10.0, 8.0, 0.0, 8.0])),
        ("thickness", n(0.2)), ("material", r("MC")),
    ]);
    // Shaft opening in corridor corner for automatic chase discovery.
    d.add("SHAFT", "SlabOpening", &[
        ("host", r("S0")), ("boundary", nl(&[0.5, 0.5, 2.5, 0.5, 2.5, 1.5, 0.5, 1.5])),
    ]);
    d.add("SP_CORR", "Space", &[("level", r("L0")), ("x", n(1.5)), ("y", n(1.0)), ("name", t("Corridor")), ("use", t("corridor"))]);
    d.add("COL1", "Column", &[
        ("x", n(5.0)), ("y", n(4.0)), ("base", r("L0")), ("top", r("L0_SOF")),
        ("section_b", n(0.4)), ("section_h", n(0.4)), ("material", r("MC")),
    ]);

    // 5 port-only systems spanning both storeys.
    d.add("CW", "MepSystem", &[("name", t("CW")), ("service", t("cold_water")), ("medium", t("water")), ("density", n(998.2)), ("viscosity", n(1.002e-3))]);
    d.add("CW_SRC", "Port", &[("system", r("CW")), ("x", n(1.0)), ("y", n(2.0)), ("z", n(0.8)), ("kind", t("source")), ("pressure", n(350_000.0))]);
    d.add("CW_S1", "Port", &[("system", r("CW")), ("x", n(8.0)), ("y", n(2.5)), ("z", n(0.9)), ("kind", t("sink")), ("flow", n(0.0003))]);
    d.add("CW_S2", "Port", &[("system", r("CW")), ("x", n(8.0)), ("y", n(6.0)), ("z", n(3.9)), ("kind", t("sink")), ("flow", n(0.0002))]);

    d.add("HW", "MepSystem", &[("name", t("HW")), ("service", t("hot_water")), ("medium", t("water")), ("density", n(983.0)), ("viscosity", n(0.00047))]);
    d.add("HW_SRC", "Port", &[("system", r("HW")), ("x", n(1.3)), ("y", n(2.0)), ("z", n(0.8)), ("kind", t("source")), ("pressure", n(320_000.0))]);
    d.add("HW_S1", "Port", &[("system", r("HW")), ("x", n(8.0)), ("y", n(3.0)), ("z", n(0.9)), ("kind", t("sink")), ("flow", n(0.0002))]);
    d.add("HW_S2", "Port", &[("system", r("HW")), ("x", n(8.0)), ("y", n(6.5)), ("z", n(3.9)), ("kind", t("sink")), ("flow", n(0.0002))]);

    d.add("DR", "MepSystem", &[("name", t("DR")), ("service", t("drainage")), ("medium", t("water")), ("density", n(1000.0)), ("viscosity", n(0.001))]);
    d.add("DR_SRC", "Port", &[("system", r("DR")), ("x", n(1.6)), ("y", n(2.0)), ("z", n(0.20)), ("kind", t("source")), ("pressure", n(101_325.0))]);
    d.add("DR_S1", "Port", &[("system", r("DR")), ("x", n(8.0)), ("y", n(3.5)), ("z", n(0.60)), ("kind", t("sink")), ("flow", n(0.0004))]);
    d.add("DR_S2", "Port", &[("system", r("DR")), ("x", n(8.0)), ("y", n(5.5)), ("z", n(3.60)), ("kind", t("sink")), ("flow", n(0.0004))]);

    d.add("SA", "MepSystem", &[("name", t("SA")), ("service", t("supply_air")), ("medium", t("air")), ("density", n(1.2)), ("viscosity", n(1.81e-5))]);
    d.add("SA_SRC", "Port", &[("system", r("SA")), ("x", n(1.9)), ("y", n(2.0)), ("z", n(2.6)), ("kind", t("source")), ("pressure", n(500.0))]);
    d.add("SA_S1", "Port", &[("system", r("SA")), ("x", n(8.0)), ("y", n(4.0)), ("z", n(2.6)), ("kind", t("sink")), ("flow", n(0.04))]);
    d.add("SA_S2", "Port", &[("system", r("SA")), ("x", n(8.0)), ("y", n(5.0)), ("z", n(5.6)), ("kind", t("sink")), ("flow", n(0.04))]);

    d.add("EL", "MepSystem", &[("name", t("EL")), ("service", t("electrical")), ("medium", t("electricity"))]);
    d.add("EL_SRC", "Port", &[("system", r("EL")), ("x", n(2.2)), ("y", n(2.0)), ("z", n(1.5)), ("kind", t("source"))]);
    d.add("EL_S1", "Port", &[("system", r("EL")), ("x", n(8.0)), ("y", n(4.5)), ("z", n(1.5)), ("kind", t("sink"))]);
    d.add("EL_S2", "Port", &[("system", r("EL")), ("x", n(8.0)), ("y", n(7.0)), ("z", n(4.5)), ("kind", t("sink"))]);

    // Dry run must leave ops empty.
    let dry = route::route_all(&d.0, route::RouteOptions { chase: None, riser: None, dry_run: true }).unwrap();
    assert!(dry.ops.is_empty());
    assert!(dry.output.chase.is_some());
    assert_eq!(dry.output.systems.len(), 5);

    // Real coordinated run.
    let plan = route::route_all(&d.0, route::RouteOptions { chase: None, riser: None, dry_run: false }).unwrap();
    assert_eq!(plan.output.cross_system_clashes, 0, "cross-system clashes: {:?}", plan.output.routed);
    assert_eq!(plan.output.total_clashes, 0, "total clashes: {:?}", plan.output.routed);
    // Automatic chase discovery picks the SlabOpening shaft void!
    let chase = plan.output.chase.unwrap();
    assert!(chase[0] >= 0.5 && chase[0] <= 2.5 && chase[1] >= 0.5 && chase[1] <= 1.5, "chase {chase:?} should lie in SHAFT");

    for op in plan.ops {
        d.0.apply(op).unwrap();
    }

    // Solve MEP: continuity ~0, every drainage segment reports valid slope & invert_ok == true!
    let sol = d.solve().unwrap();
    assert!(sol["continuity_residual"].as_f64().unwrap() < 1e-10);
    let drain_segs: Vec<&Json> = sol["segments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["service"].as_str() == Some("drainage"))
        .collect();
    assert!(!drain_segs.is_empty());
    for ds in drain_segs {
        assert_eq!(ds["invert_ok"], Json::Bool(true), "drainage seg failed invert check: {ds}");
    }

    // Exact model clash report has zero hard clashes.
    let compiled = bim_model::Model::compile(&d.0);
    let clash_report = bim_model::clash::clash(&d.0, &compiled, bim_model::clash::DEFAULT_CLEARANCE);
    assert!(clash_report.hard.is_empty(), "hard clashes after route --all: {:?}", clash_report.hard);
}


