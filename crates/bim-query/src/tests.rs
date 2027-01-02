use super::*;

fn q(program: &str, atom: &str, mode: Mode) -> Result<Vec<Row>, QueryError> {
    query(program, atom, &EmptyEdb, mode)
}

fn rows(program: &str, atom: &str) -> Vec<Vec<String>> {
    let a = q(program, atom, Mode::SemiNaive).unwrap();
    let b = q(program, atom, Mode::Naive).unwrap();
    assert_eq!(a, b, "semi-naive and naive disagree");
    a.iter().map(|r| r.iter().map(|v| v.to_string()).collect()).collect()
}

fn program_error(program: &str, atom: &str) -> String {
    match q(program, atom, Mode::SemiNaive) {
        Err(QueryError::Program(m)) => m,
        other => panic!("wanted a program error, got {other:?}"),
    }
}

#[test]
fn parses_rules_facts_negation_comments_and_escapes() {
    let p = parse_program(
        "% comment\nedge(\"a\", 1).  // another\nedge(\"b\\\"c\", -2.5e1).\np(X) :- edge(X, _), not q(X).\nz.\n",
    )
    .unwrap();
    assert_eq!(p.rules.len(), 4);
    assert_eq!(p.rules[0].head.args[1], Term::Const(Val::num(1.0)));
    assert_eq!(p.rules[1].head.args[0], Term::Const(Val::str("b\"c")));
    assert_eq!(p.rules[1].head.args[1], Term::Const(Val::num(-25.0)));
    assert!(p.rules[2].body[1].negated);
    assert_eq!(p.rules[2].body[0].atom.args[1], Term::Wildcard);
    assert!(p.rules[3].head.args.is_empty());
    assert_eq!(parse_atom("path(\"a\", X).").unwrap().args.len(), 2);
}

#[test]
fn syntax_errors_name_the_place() {
    for (text, place) in [
        ("p(X) :- e(X, Y.\n", "program:1:15"),
        ("p(\"a).\n", "program:1:3"),
        ("p(a).\n", "program:1:3"),
        ("p(1) q(2).\n", "program:1:6"),
        ("p(1)\n", "program:2:1"),
        ("p(1x).\n", "program:1:3"),
    ] {
        let m = match parse_program(text) {
            Err(QueryError::Program(m)) => m,
            other => panic!("{text:?}: {other:?}"),
        };
        assert!(m.contains(place) && m.contains("syntax error"), "{text:?}: {m}");
    }
    assert!(parse_atom("p(X) q").is_err());
}

#[test]
fn transitive_closure_three_ways() {
    let facts = "e(\"a\",\"b\"). e(\"b\",\"c\"). e(\"c\",\"a\"). e(\"c\",\"d\"). e(\"a\",\"b\").\n";
    let mut want = Vec::new();
    for x in ["a", "b", "c"] {
        for y in ["a", "b", "c", "d"] {
            want.push(vec![x.to_string(), y.to_string()]);
        }
    }
    for rules in [
        "p(X,Y) :- e(X,Y). p(X,Z) :- p(X,Y), e(Y,Z).",
        "p(X,Y) :- e(X,Y). p(X,Z) :- e(X,Y), p(Y,Z).",
        "p(X,Y) :- e(X,Y). p(X,Z) :- p(X,Y), p(Y,Z).",
    ] {
        assert_eq!(rows(&format!("{facts}{rules}"), "p(X, Y)"), want, "{rules}");
    }
    // Query constants and repeated query variables filter; constants are reported.
    let prog = format!("{facts}p(X,Y) :- e(X,Y). p(X,Z) :- p(X,Y), e(Y,Z).");
    assert_eq!(rows(&prog, "p(\"d\", Y)"), Vec::<Vec<String>>::new());
    assert_eq!(rows(&prog, "p(X, X)").len(), 3);
    assert_eq!(rows(&prog, "p(\"a\", \"d\")"), vec![vec!["a".to_string(), "d".to_string()]]);
    assert_eq!(rows(&prog, "nothing(X)"), Vec::<Vec<String>>::new());
}

#[test]
fn stratified_negation_and_numbers() {
    let prog = "n(1). n(2). n(3.0). big(X) :- n(X), not small(X). small(X) :- n(X), not mid(X). mid(2).";
    // small = {1, 3}; big = {2}.
    assert_eq!(rows(prog, "big(X)"), vec![vec!["2.0".to_string()]]);
    assert_eq!(rows(prog, "small(3)"), vec![vec!["3.0".to_string()]]);
    let r = q("w(\"a\", 3.0). w(\"c\", 3). w(\"d\", -0.0). t(X) :- w(X, 3). z(X) :- w(X, 0).", "t(X)", Mode::Naive)
        .unwrap();
    assert_eq!(r, vec![vec![Val::str("a")], vec![Val::str("c")]]);
    assert_eq!(q("w(\"d\", -0.0). z(X) :- w(X, 0).", "z(X)", Mode::Naive).unwrap().len(), 1);
}

#[test]
fn rows_sorted_numbers_before_strings_and_deduplicated() {
    let r = q("v(\"b\"). v(10). v(9). v(\"a\"). v(9.0). u(X, \"k\") :- v(X). u(X, \"k\") :- v(X).", "u(X, Y)", Mode::SemiNaive)
        .unwrap();
    let shown: Vec<String> = r.iter().map(|r| r[0].to_string()).collect();
    assert_eq!(shown, ["9.0", "10.0", "a", "b"]);
}

#[test]
fn unstratifiable_unsafe_and_inconsistent_programs_are_rejected() {
    let m = program_error("e(1,2). p(X) :- e(X,Y), not q(X). q(X) :- e(X,Y), not p(X).", "p(X)");
    assert!(m.contains("not stratifiable"), "{m}");
    let m = program_error("e(1,2). p(X) :- e(X,Y), not p(Y).", "p(X)");
    assert!(m.contains("not stratifiable"), "{m}");
    assert!(program_error("p(X) :- e(Y).", "p(X)").contains("unsafe"));
    assert!(program_error("p(X).", "p(X)").contains("unsafe"));
    assert!(program_error("p(X) :- e(X), not f(X, Z).", "p(X)").contains("unsafe"));
    assert!(program_error("p(_) :- e(X).", "p(X)").contains("unsafe"));
    assert!(program_error("e(1). e(1, 2).", "e(X)").contains("argument"));
    assert!(program_error("e(1).", "e(X, Y)").contains("argument"));
    assert!(program_error("entity(\"a\", \"b\").", "entity(X, Y)").contains("built-in"));
    assert!(program_error("p(X) :- entity(X).", "p(X)").contains("built-in"));
    // Negation through a lower stratum, and anonymous variables in a negated atom, are fine.
    assert_eq!(rows("e(1,2). e(2,3). s(X) :- e(X,_). t(Y) :- e(_,Y), not s(Y).", "t(Y)"), vec![vec!["3.0"]]);
}

/// Semi-naive and naive evaluation agree on random graphs with recursion and negation.
#[test]
fn semi_naive_matches_naive_on_random_programs() {
    let mut seed: u64 = 0x5eed;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..20 {
        let mut text = String::new();
        for _ in 0..40 {
            text.push_str(&format!("e({}, {}).\n", rnd(25), rnd(25)));
        }
        text.push_str(
            "p(X,Y) :- e(X,Y).\np(X,Z) :- p(X,Y), p(Y,Z).\nq(X,Z) :- e(X,Y), q(Y,Z).\nq(X,Y) :- e(X,Y), not p(Y,X).\n\
             n(X) :- e(X,_).\nn(Y) :- e(_,Y).\nr(X,Y) :- n(X), n(Y), not p(X,Y), not q(Y,X).\n",
        );
        for atom in ["p(X,Y)", "q(X,Y)", "r(X,Y)"] {
            let a = q(&text, atom, Mode::SemiNaive).unwrap();
            let b = q(&text, atom, Mode::Naive).unwrap();
            assert_eq!(a, b, "{atom}");
        }
    }
}

#[test]
fn seven_new_v4_datalog_relations_return_exact_rows() {
    use bim_doc::{Document, EntityId, Op, Value};
    use bim_model::links::{mount_link, ModelLinkSpec};
    use bim_model::Model;
    use bim_plugin::EngineContext;
    use std::collections::HashMap;

    let mut doc = Document::new();
    let mut names = HashMap::new();
    let mut create = |doc: &mut Document, name: &str, kind: &str| {
        let id = EntityId::derive(name);
        names.insert(id, name.to_string());
        doc.apply(Op::Create { id, kind: kind.to_string() }).unwrap();
        doc.apply(Op::Set { id, key: "_name".to_string(), value: Value::Text(name.to_string()) }).unwrap();
        id
    };
    let set = |doc: &mut Document, id: EntityId, key: &str, value: Value| {
        doc.apply(Op::Set { id, key: key.to_string(), value }).unwrap();
    };

    let l0 = create(&mut doc, "L0", "Level");
    set(&mut doc, l0, "elevation", Value::Num(0.0));
    let l1 = create(&mut doc, "L1", "Level");
    set(&mut doc, l1, "elevation", Value::Num(3.0));

    let p_exist = create(&mut doc, "P_EXIST", "Phase");
    set(&mut doc, p_exist, "name", Value::Text("Existing".into()));
    set(&mut doc, p_exist, "order", Value::Num(0.0));
    let p_new = create(&mut doc, "P_NEW", "Phase");
    set(&mut doc, p_new, "name", Value::Text("New".into()));
    set(&mut doc, p_new, "order", Value::Num(1.0));

    let t1 = create(&mut doc, "T1", "ScheduleTask");
    set(&mut doc, t1, "wbs", Value::Text("1.1".into()));
    set(&mut doc, t1, "name", Value::Text("Structure".into()));
    set(&mut doc, t1, "start_day", Value::Num(0.0));
    set(&mut doc, t1, "duration_days", Value::Num(10.0));

    let mat = create(&mut doc, "MC", "Material");
    set(&mut doc, mat, "name", Value::Text("concrete".into()));
    let wt = create(&mut doc, "WT1", "WallType");
    set(&mut doc, wt, "layer_thickness", Value::List(vec![Value::Num(0.2)]));
    set(&mut doc, wt, "layer_material", Value::List(vec![Value::Ref(mat)]));
    set(&mut doc, wt, "layer_role", Value::List(vec![Value::Text("core".into())]));

    // W_KEEP: created in P_EXIST, never demolished, bound to T1
    let w_keep = create(&mut doc, "W_KEEP", "Wall");
    set(&mut doc, w_keep, "level", Value::Ref(l0));
    set(&mut doc, w_keep, "type", Value::Ref(wt));
    set(&mut doc, w_keep, "x1", Value::Num(0.0));
    set(&mut doc, w_keep, "y1", Value::Num(0.0));
    set(&mut doc, w_keep, "x2", Value::Num(6.0));
    set(&mut doc, w_keep, "y2", Value::Num(0.0));
    set(&mut doc, w_keep, "height", Value::Num(3.0));
    set(&mut doc, w_keep, "phase_created", Value::Ref(p_exist));
    set(&mut doc, w_keep, "wbs_task", Value::Ref(t1));

    // D_IN_KEEP: inherits phase_created from W_KEEP
    let d1 = create(&mut doc, "D1", "Opening");
    set(&mut doc, d1, "host", Value::Ref(w_keep));
    set(&mut doc, d1, "kind", Value::Text("door".into()));
    set(&mut doc, d1, "offset", Value::Num(1.0));
    set(&mut doc, d1, "sill", Value::Num(0.0));
    set(&mut doc, d1, "width", Value::Num(0.9));
    set(&mut doc, d1, "height", Value::Num(2.1));

    // W_DEMO: created in P_EXIST, demolished in P_NEW
    let w_demo = create(&mut doc, "W_DEMO", "Wall");
    set(&mut doc, w_demo, "level", Value::Ref(l0));
    set(&mut doc, w_demo, "type", Value::Ref(wt));
    set(&mut doc, w_demo, "x1", Value::Num(0.0));
    set(&mut doc, w_demo, "y1", Value::Num(4.0));
    set(&mut doc, w_demo, "x2", Value::Num(6.0));
    set(&mut doc, w_demo, "y2", Value::Num(4.0));
    set(&mut doc, w_demo, "height", Value::Num(3.0));
    set(&mut doc, w_demo, "phase_created", Value::Ref(p_exist));
    set(&mut doc, w_demo, "phase_demolished", Value::Ref(p_new));

    // W_BAD: dangling level ref produces geom.dangling_ref diagnostic
    let w_bad = create(&mut doc, "W_BAD", "Wall");
    set(&mut doc, w_bad, "level", Value::Ref(EntityId::derive("GONE_LEVEL")));
    set(&mut doc, w_bad, "type", Value::Ref(wt));
    set(&mut doc, w_bad, "x1", Value::Num(0.0));
    set(&mut doc, w_bad, "y1", Value::Num(8.0));
    set(&mut doc, w_bad, "x2", Value::Num(4.0));
    set(&mut doc, w_bad, "y2", Value::Num(8.0));
    set(&mut doc, w_bad, "height", Value::Num(3.0));
    set(&mut doc, w_bad, "phase_demolished", Value::Ref(p_new));

    // Slab S1 penetrated by Chimney CH1
    let s1 = create(&mut doc, "S1", "Slab");
    set(&mut doc, s1, "level", Value::Ref(l1));
    set(
        &mut doc,
        s1,
        "boundary",
        Value::List(vec![
            Value::Num(0.0), Value::Num(0.0),
            Value::Num(6.0), Value::Num(0.0),
            Value::Num(6.0), Value::Num(6.0),
            Value::Num(0.0), Value::Num(6.0),
        ]),
    );
    set(&mut doc, s1, "thickness", Value::Num(0.2));

    let ch1 = create(&mut doc, "CH1", "Chimney");
    set(&mut doc, ch1, "level", Value::Ref(l0));
    set(&mut doc, ch1, "x", Value::Num(3.0));
    set(&mut doc, ch1, "y", Value::Num(3.0));
    set(&mut doc, ch1, "width", Value::Num(0.6));
    set(&mut doc, ch1, "depth", Value::Num(0.6));
    set(&mut doc, ch1, "height", Value::Num(5.0));
    set(&mut doc, ch1, "material", Value::Ref(mat));

    // AssemblyDefinition + AssemblyInstance
    let asm_def = create(&mut doc, "ASM_DEF", "AssemblyDefinition");
    set(&mut doc, asm_def, "name", Value::Text("Core".into()));
    set(&mut doc, asm_def, "members", Value::List(vec![Value::Ref(w_keep)]));
    let asm_inst = create(&mut doc, "ASM_1", "AssemblyInstance");
    set(&mut doc, asm_inst, "definition", Value::Ref(asm_def));
    set(&mut doc, asm_inst, "level", Value::Ref(l0));
    set(
        &mut doc,
        asm_inst,
        "transform",
        Value::List(vec![
            Value::Num(1.0), Value::Num(0.0), Value::Num(0.0), Value::Num(0.0),
            Value::Num(0.0), Value::Num(1.0), Value::Num(0.0), Value::Num(0.0),
            Value::Num(0.0), Value::Num(0.0), Value::Num(1.0), Value::Num(0.0),
            Value::Num(0.0), Value::Num(0.0), Value::Num(0.0), Value::Num(1.0),
        ]),
    );

    // Electrical Panelboard + Circuit
    let sys = create(&mut doc, "EL1", "MepSystem");
    set(&mut doc, sys, "name", Value::Text("Power".into()));
    set(&mut doc, sys, "service", Value::Text("electrical".into()));
    set(&mut doc, sys, "medium", Value::Text("electricity".into()));
    let pnl = create(&mut doc, "PNL_A", "Panelboard");
    set(&mut doc, pnl, "system", Value::Ref(sys));
    set(&mut doc, pnl, "level", Value::Ref(l0));
    set(&mut doc, pnl, "x", Value::Num(1.0));
    set(&mut doc, pnl, "y", Value::Num(1.0));
    set(&mut doc, pnl, "z", Value::Num(1.5));
    set(&mut doc, pnl, "voltage", Value::Num(230.0));
    set(&mut doc, pnl, "max_amps", Value::Num(100.0));
    let circ = create(&mut doc, "CKT_1", "Circuit");
    set(&mut doc, circ, "panel", Value::Ref(pnl));
    set(&mut doc, circ, "voltage", Value::Num(230.0));
    set(&mut doc, circ, "loads", Value::List(vec![]));
    set(&mut doc, circ, "load_watts", Value::List(vec![]));
    set(&mut doc, circ, "conductor_area", Value::Num(2.5e-6));
    set(&mut doc, circ, "resistivity", Value::Num(1.72e-8));
    set(&mut doc, circ, "length", Value::Num(15.0));

    // Active ModelLink + inactive ModelLink
    let link_on = create(&mut doc, "LINK_S", "ModelLink");
    set(&mut doc, link_on, "path", Value::Text("struct".into()));
    set(&mut doc, link_on, "discipline", Value::Text("struct".into()));
    set(&mut doc, link_on, "active", Value::Bool(true));

    let link_off = create(&mut doc, "LINK_OFF", "ModelLink");
    set(&mut doc, link_off, "path", Value::Text("old".into()));
    set(&mut doc, link_off, "discipline", Value::Text("arch".into()));
    set(&mut doc, link_off, "active", Value::Bool(false));

    // Build linked submodel with one column C_SUB
    let mut sub_doc = Document::new();
    let sl0 = EntityId::derive("SL0");
    sub_doc.apply(Op::Create { id: sl0, kind: "Level".into() }).unwrap();
    set(&mut sub_doc, sl0, "_name", Value::Text("SL0".into()));
    set(&mut sub_doc, sl0, "elevation", Value::Num(0.0));
    let sl1 = EntityId::derive("SL1");
    sub_doc.apply(Op::Create { id: sl1, kind: "Level".into() }).unwrap();
    set(&mut sub_doc, sl1, "_name", Value::Text("SL1".into()));
    set(&mut sub_doc, sl1, "elevation", Value::Num(3.0));
    let c_sub = EntityId::derive("C_SUB");
    sub_doc.apply(Op::Create { id: c_sub, kind: "Column".into() }).unwrap();
    set(&mut sub_doc, c_sub, "_name", Value::Text("C_SUB".into()));
    set(&mut sub_doc, c_sub, "x", Value::Num(2.0));
    set(&mut sub_doc, c_sub, "y", Value::Num(2.0));
    set(&mut sub_doc, c_sub, "base", Value::Ref(sl0));
    set(&mut sub_doc, c_sub, "top", Value::Ref(sl1));
    set(&mut sub_doc, c_sub, "section_b", Value::Num(0.3));
    set(&mut sub_doc, c_sub, "section_h", Value::Num(0.3));
    let sub_model = Model::compile(&sub_doc);

    let mut host_model = Model::compile(&doc);
    let ident = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    mount_link(
        &mut host_model,
        &doc,
        &ModelLinkSpec {
            id: link_on,
            name: "LINK_S".into(),
            path: "struct".into(),
            discipline: "struct".into(),
            transform: ident,
            active: true,
        },
        &sub_model,
    );
    mount_link(
        &mut host_model,
        &doc,
        &ModelLinkSpec {
            id: link_off,
            name: "LINK_OFF".into(),
            path: "old".into(),
            discipline: "arch".into(),
            transform: ident,
            active: false,
        },
        &sub_model,
    );

    let ctx = EngineContext::new(&doc).with_names(names);
    let edb = DocumentEdb::with_model(&ctx, &host_model);
    let str_rows = |atom: &str| -> Vec<Vec<String>> {
        let a = query("", atom, &edb, Mode::SemiNaive).unwrap();
        let b = query("", atom, &edb, Mode::Naive).unwrap();
        assert_eq!(a, b, "semi-naive vs naive mismatch for {atom}");
        a.into_iter().map(|r| r.into_iter().map(|v| v.to_string()).collect()).collect()
    };

    assert_eq!(str_rows("diagnostic(E, C)"), vec![vec!["W_BAD", "geom.dangling_ref"]]);
    assert_eq!(str_rows("penetrates(P, H)"), vec![vec!["CH1", "S1"]]);
    assert_eq!(
        str_rows("phase(E, C, D)"),
        vec![
            vec!["D1", "P_EXIST", ""],
            vec!["W_BAD", "", "P_NEW"],
            vec!["W_DEMO", "P_EXIST", "P_NEW"],
            vec!["W_KEEP", "P_EXIST", ""],
        ]
    );
    assert_eq!(str_rows("linked_entity(L, E, K)"), vec![vec!["LINK_S", "LINK_S/C_SUB", "Column"]]);
    assert_eq!(str_rows("assembly(I, D)"), vec![vec!["ASM_1", "ASM_DEF"]]);
    assert_eq!(str_rows("panel_feeds(P, C)"), vec![vec!["PNL_A", "CKT_1"]]);
    assert_eq!(str_rows("schedule_task(E, T)"), vec![vec!["W_KEEP", "T1"]]);

    // Check builtin arity errors reject wrong arity on all 7 new relations.
    for bad in [
        "diagnostic(E)",
        "penetrates(P)",
        "phase(E, C)",
        "linked_entity(L, E)",
        "assembly(I)",
        "panel_feeds(P)",
        "schedule_task(E)",
    ] {
        assert!(query("", bad, &edb, Mode::SemiNaive).is_err(), "expected arity error for {bad}");
    }
}
