//! `bim bench --elements <n> [--json]`: synthetic stress-corpus benchmark (`T7.5`, spec/cli.md).

use std::ffi::OsString;
use std::hint::black_box;
use std::io::Write;
use std::time::Instant;

use bim_bench::{build_triangle_bvh, generate, orbit_camera_and_section_box};
use bim_doc::{EntityId, Op, Value};
use bim_model::Session;
use bim_render::gpu::{GpuRenderer, RenderOptions, RenderQuality, RenderStyle};
use bim_render::RenderScene;

use crate::CliError;

const FORM: &str = "bench --elements <n> [--json]";
const FRAMES: usize = 300;
const RAYCAST_COUNT: usize = 200;
const RENDER_WIDTH: u32 = 800;
const RENDER_HEIGHT: u32 = 600;

/// Executes `bim bench`.
pub(crate) fn bench(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let usage = |what: String| CliError::Usage(format!("`bim {FORM}`: {what}"));

    let mut elements_arg: Option<&OsString> = None;
    let mut json_mode = false;

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--elements") => {
                let v = it.next().ok_or_else(|| usage("`--elements` needs a value".into()))?;
                if elements_arg.is_some() {
                    return Err(usage("`--elements` given twice".into()));
                }
                elements_arg = Some(v);
            }
            Some("--json") => {
                if json_mode {
                    return Err(usage("`--json` given twice".into()));
                }
                json_mode = true;
            }
            Some(s) => return Err(usage(format!("unknown operand `{s}`"))),
            None => return Err(usage("non-UTF-8 argument".into())),
        }
    }

    let raw_n = elements_arg
        .ok_or_else(|| usage("`--elements` is required".into()))?
        .to_str()
        .ok_or_else(|| usage("`--elements` value is not valid UTF-8".into()))?;
    let target_elements: usize = raw_n
        .parse()
        .map_err(|_| usage(format!("invalid `--elements` count `{raw_n}`")))?;
    if target_elements == 0 {
        return Err(usage("`--elements` must be positive".into()));
    }

    // 1. Build corpus, incremental Session, and RenderScene.
    let t_build = Instant::now();
    let corpus = generate(target_elements);
    let mut session = Session::from_document(&corpus.doc);
    let mut scene = RenderScene::new();
    let est_elems = session.solid_ids().len();
    scene.reserve(est_elems, est_elems * 48, est_elems * 22);
    for (_, id) in session.solid_ids() {
        if session.document().get(*id).map_or(false, |e| e.kind == "Opening") {
            continue;
        }
        if let Some(m) = session.mesh_by_id(*id) {
            scene.set_mesh(*id, &m.positions, &m.triangles);
        }
    }
    scene.flush();
    let build_ms = t_build.elapsed().as_secs_f64() * 1000.0;

    let elements = scene.instance_mesh().len();
    let triangles = scene.triangle_count();

    // 2. Upload scene to native wgpu renderer before timing incremental updates & frames.
    let renderer = GpuRenderer::new().map_err(|e| CliError::Input(e.to_string()))?;
    let mut gpu = renderer.upload_scene(&scene);

    // 3. Measure incremental edit latency: one wall thickness edit + one level elevation edit,
    // including RenderScene dirty-range flush and GPU instance-buffer update.
    let t_incr = Instant::now();
    apply_and_sync(
        &mut session,
        &mut scene,
        &renderer,
        &mut gpu,
        vec![Op::Set {
            id: corpus.edit_wall_id,
            key: "type".to_string(),
            value: Value::Ref(corpus.thick_wall_type_id),
        }],
    );
    apply_and_sync(
        &mut session,
        &mut scene,
        &renderer,
        &mut gpu,
        vec![Op::Set {
            id: corpus.edit_level_id,
            key: "elevation".to_string(),
            value: Value::Num(corpus.edit_level_new_elev),
        }],
    );
    let incremental_ms = t_incr.elapsed().as_secs_f64() * 1000.0;

    // 4. Warm up shader pipelines once, then time 300 frames of orbit + section-box moves.
    let (warm_cam, warm_box) = orbit_camera_and_section_box(corpus.bounds, 0, FRAMES);
    renderer
        .render_cached(
            &mut gpu,
            &scene,
            &RenderOptions {
                width: RENDER_WIDTH,
                height: RENDER_HEIGHT,
                camera: warm_cam,
                section_box: warm_box,
                ssao: false,
                sun: [35.0, 45.0],
                style: RenderStyle::Realistic,
                quality: RenderQuality::Interactive,
                has_site_terrain: false,
            },
            false,
        )
        .map_err(|e| CliError::Input(e.to_string()))?;

    let mut frame_times = Vec::with_capacity(FRAMES);
    for frame in 0..FRAMES {
        let (camera, section_box) = orbit_camera_and_section_box(corpus.bounds, frame, FRAMES);
        let opts = RenderOptions {
            width: RENDER_WIDTH,
            height: RENDER_HEIGHT,
            camera,
            section_box,
            ssao: false,
            sun: [35.0, 45.0],
            style: RenderStyle::Realistic,
            quality: RenderQuality::Interactive,
            has_site_terrain: false,
        };
        let t_frame = Instant::now();
        renderer
            .render_cached(&mut gpu, &scene, &opts, false)
            .map_err(|e| CliError::Input(e.to_string()))?;
        frame_times.push(t_frame.elapsed().as_secs_f64() * 1000.0);
    }
    frame_times.sort_by(f64::total_cmp);
    let frame_ms_p50 = frame_times[FRAMES / 2];
    let frame_ms_p95 = frame_times[FRAMES - FRAMES / 20];

    // 5. Measure SAH BVH raycast latency over the full triangle soup.
    let bvh = build_triangle_bvh(&scene);
    let [x0, y0, z0, x1, y1, z1] = corpus.bounds;
    let cx = 0.5 * (x0 + x1);
    let cy = 0.5 * (y0 + y1);
    let cz = 0.5 * (z0 + z1);
    let radius = (x1 - x0).max(y1 - y0).max(10.0) * 0.8;
    let t_ray = Instant::now();
    for i in 0..RAYCAST_COUNT {
        let a = (i as f64) * 0.618_033_988_75 * std::f64::consts::TAU;
        let dz = ((i as f64) * 0.37).sin() * (z1 - z0).max(3.5) * 0.4;
        let origin = [cx + radius * a.cos(), cy + radius * a.sin(), cz + dz];
        let dir = [cx - origin[0], cy - origin[1], cz - origin[2]];
        let _ = black_box(bvh.raycast(origin, dir));
    }
    let raycast_us = (t_ray.elapsed().as_secs_f64() * 1_000_000.0) / (RAYCAST_COUNT as f64);

    if json_mode {
        let mut obj = serde_json::Map::new();
        obj.insert("elements".into(), serde_json::json!(elements));
        obj.insert("triangles".into(), serde_json::json!(triangles));
        obj.insert("build_ms".into(), serde_json::json!(build_ms));
        obj.insert("incremental_ms".into(), serde_json::json!(incremental_ms));
        obj.insert("frame_ms_p50".into(), serde_json::json!(frame_ms_p50));
        obj.insert("frame_ms_p95".into(), serde_json::json!(frame_ms_p95));
        obj.insert("raycast_us".into(), serde_json::json!(raycast_us));
        writeln!(out, "{}", serde_json::Value::Object(obj))
            .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
    } else {
        writeln!(
            out,
            "elements={elements} triangles={triangles} build_ms={build_ms:.2} incremental_ms={incremental_ms:.2} frame_ms_p50={frame_ms_p50:.2} frame_ms_p95={frame_ms_p95:.2} raycast_us={raycast_us:.2} adapter=\"{}\"",
            renderer.adapter_info()
        )
        .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
    }

    let missed = incremental_ms >= 50.0 || frame_ms_p95 >= 16.6;
    Ok(if missed { 1 } else { 0 })
}

fn apply_and_sync(
    session: &mut Session,
    scene: &mut RenderScene,
    renderer: &GpuRenderer,
    gpu: &mut bim_render::gpu::GpuScene,
    ops: Vec<Op>,
) {
    let stats = session.apply(ops);
    let z_map: std::collections::HashMap<EntityId, f64> =
        stats.rigid_z_shifts.iter().copied().collect();
    for name in &stats.solids {
        let id: EntityId = session.resolve(name);
        if session.document().get(id).map_or(false, |e| e.kind == "Opening") {
            continue;
        }
        if let Some(&dz) = z_map.get(&id) {
            if scene.translate_entity_z(id, dz) {
                continue;
            }
        }
        if let Some(m) = session.mesh_by_id(id) {
            scene.set_mesh(id, &m.positions, &m.triangles);
        }
    }
    let dirty = scene.flush();
    renderer.update_scene(gpu, scene, &dirty);
}
