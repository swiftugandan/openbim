use std::hint::black_box;

use bim_bench::{build_triangle_bvh, generate};
use bim_doc::{Op, Value};
use bim_model::Session;
use bim_render::{Frustum, RenderScene};
use criterion::{criterion_group, criterion_main, Criterion};

fn build_scene_from_session(session: &Session) -> RenderScene {
    let mut scene = RenderScene::new();
    for (_, id) in session.solid_ids() {
        if session.document().get(*id).map_or(false, |e| e.kind == "Opening") {
            continue;
        }
        if let Some(m) = session.mesh_by_id(*id) {
            scene.set_mesh(*id, &m.positions, &m.triangles);
        }
    }
    scene.flush();
    scene
}

fn bench_compile(c: &mut Criterion) {
    let corpus = generate(200);
    c.bench_function("compile_200_elements", |b| {
        b.iter(|| {
            let session = Session::from_document(black_box(&corpus.doc));
            let scene = build_scene_from_session(&session);
            black_box(scene.triangle_count())
        });
    });
}

fn bench_incremental(c: &mut Criterion) {
    let corpus = generate(2_000);
    let mut session = Session::from_document(&corpus.doc);
    let mut scene = build_scene_from_session(&session);
    let orig_wall_type = match corpus.doc.get(corpus.edit_wall_id).and_then(|e| e.props.get("type")) {
        Some(v) => v.clone(),
        None => Value::Ref(corpus.thick_wall_type_id),
    };
    let orig_elev = match corpus.doc.get(corpus.edit_level_id).and_then(|e| e.props.get("elevation")) {
        Some(v) => v.clone(),
        None => Value::Num(0.0),
    };
    let mut toggle = false;
    c.bench_function("incremental_wall_and_level_2000", |b| {
        b.iter(|| {
            toggle = !toggle;
            let wt = if toggle {
                Value::Ref(corpus.thick_wall_type_id)
            } else {
                orig_wall_type.clone()
            };
            let elev = if toggle {
                Value::Num(corpus.edit_level_new_elev)
            } else {
                orig_elev.clone()
            };
            let stats = session.apply(vec![
                Op::Set { id: corpus.edit_wall_id, key: "type".into(), value: wt },
                Op::Set { id: corpus.edit_level_id, key: "elevation".into(), value: elev },
            ]);
            for name in &stats.solids {
                let id = session.resolve(name);
                if session.document().get(id).map_or(false, |e| e.kind == "Opening") {
                    continue;
                }
                if let Some(m) = session.mesh_by_id(id) {
                    scene.set_mesh(id, &m.positions, &m.triangles);
                }
            }
            black_box(scene.flush().len())
        });
    });
}

fn bench_raycast(c: &mut Criterion) {
    let corpus = generate(2_000);
    let session = Session::from_document(&corpus.doc);
    let scene = build_scene_from_session(&session);
    let bvh = build_triangle_bvh(&scene);
    let [x0, y0, z0, x1, y1, z1] = corpus.bounds;
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let cz = 0.5 * (z0 + z1);
    let mut idx = 0usize;
    c.bench_function("raycast_2000_elements", |b| {
        b.iter(|| {
            idx = idx.wrapping_add(1);
            let a = (idx as f64) * 0.618_033_988_75 * std::f64::consts::TAU;
            let origin = [cx + 80.0 * a.cos(), cy + 80.0 * a.sin(), cz + 10.0];
            let dir = [cx - origin[0], cy - origin[1], cz - origin[2]];
            black_box(bvh.raycast(origin, dir))
        });
    });
}

fn bench_cull(c: &mut Criterion) {
    let corpus = generate(2_000);
    let session = Session::from_document(&corpus.doc);
    let scene = build_scene_from_session(&session);
    let [x0, y0, z0, x1, y1, z1] = corpus.bounds;
    let mx = 0.5 * (x0 + x1);
    let my = 0.5 * (y0 + y1);
    let frustum = Frustum::new([
        [1.0, 0.0, 0.0, -x0],
        [-1.0, 0.0, 0.0, mx],
        [0.0, 1.0, 0.0, -y0],
        [0.0, -1.0, 0.0, my],
        [0.0, 0.0, 1.0, -z0],
        [0.0, 0.0, -1.0, z1],
    ]);
    c.bench_function("cull_2000_elements", |b| {
        b.iter(|| black_box(scene.cull(black_box(&frustum)).len()));
    });
}

criterion_group!(benches, bench_compile, bench_incremental, bench_raycast, bench_cull);
criterion_main!(benches);
