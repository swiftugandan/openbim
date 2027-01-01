//! Synthetic hospital/city stress-corpus generator and helpers for `bim bench` and Criterion
//! benchmarks (`T7.5`).
//!
//! Every call to [`generate`] with the same `target_elements` produces the exact same
//! [`bim_doc::Document`]: a campus of multi-story buildings composed of repeating 10-element room
//! modules (2 walls with door/window openings, 1 T-joined partition wall, 1 floor slab, 2 columns,
//! 2 beams, 1 round HVAC return duct, and 1 rectangular HVAC supply duct). Each 10-element module
//! compiles to `>= 208` triangles, so `--elements 100000` yields `100,000` drawable parametric
//! elements and `>= 2,080,000` triangles.

#![forbid(unsafe_code)]

use bim_doc::{Document, EntityId, Op, Value};
use bim_render::gpu::Camera;
use bim_render::RenderScene;
use bim_spatial::{Bvh, Triangle};

const BAY_X: f64 = 6.0;
const BAY_Y: f64 = 5.0;
const FLOOR_H: f64 = 3.5;
const SLAB_T: f64 = 0.20;
const WALL_H: f64 = FLOOR_H - SLAB_T;
const BLDG_GAP_X: f64 = 18.0;
const BLDG_GAP_Y: f64 = 18.0;
const BAYS_X_PER_FLOOR: usize = 10;
const BAYS_Y_PER_FLOOR: usize = 5;
const BAYS_PER_FLOOR: usize = BAYS_X_PER_FLOOR * BAYS_Y_PER_FLOOR; // 50 modules = 500 elements/floor
const FLOORS_PER_BLDG: usize = 20;
const BLDG_COLS: usize = 5;
const ELEMENTS_PER_MODULE: usize = 10;

/// Generated stress corpus plus stable entity handles for incremental-edit benchmarks.
pub struct Corpus {
    pub doc: Document,
    pub target_elements: usize,
    /// Number of drawable building elements planned (`>= target_elements`).
    pub planned_elements: usize,
    /// Wall whose `type` ref is switched to `thick_wall_type_id` for the thickness edit.
    pub edit_wall_id: EntityId,
    /// Thicker wall type (`0.30 m`) already present in `doc` so `edit_wall_id` can switch to it.
    pub thick_wall_type_id: EntityId,
    /// Middle floor level moved upward for the level-elevation edit.
    pub edit_level_id: EntityId,
    /// New elevation for `edit_level_id`.
    pub edit_level_new_elev: f64,
    /// Approximate campus world bounds `[x0, y0, z0, x1, y1, z1]`.
    pub bounds: [f64; 6],
}

fn num(x: f64) -> Value {
    Value::Num(x)
}

fn r(id: EntityId) -> Value {
    Value::Ref(id)
}

struct IdGen(u128);

impl IdGen {
    fn next(&mut self) -> EntityId {
        self.0 += 1;
        EntityId::new_ulid(0, self.0)
    }
}

fn push_entity(doc: &mut Document, id: EntityId, kind: &str, name: String, props: Vec<(&str, Value)>) {
    doc.apply(Op::Create { id, kind: kind.to_string() }).expect("fresh ulid");
    doc.apply(Op::Set { id, key: "_name".to_string(), value: Value::Text(name) }).expect("set name");
    doc.apply(Op::Set { id, key: "_schema".to_string(), value: num(f64::from(Document::SCHEMA_VERSION)) }).expect("set schema");
    for (k, v) in props {
        doc.apply(Op::Set { id, key: k.to_string(), value: v }).expect("set prop");
    }
}

/// Generates a deterministic synthetic hospital/city campus with at least `target_elements`
/// drawable parametric elements.
pub fn generate(target_elements: usize) -> Corpus {
    let modules = target_elements.max(ELEMENTS_PER_MODULE).div_ceil(ELEMENTS_PER_MODULE);
    let total_floors = modules.div_ceil(BAYS_PER_FLOOR);
    let num_bldgs = total_floors.div_ceil(FLOORS_PER_BLDG);

    let mut ids = IdGen(0);
    let mut doc = Document::new();

    // Shared layer materials, referenced from the wall types' `layer_material`.
    let mat_concrete = ids.next();
    push_entity(&mut doc, mat_concrete, "Material", "M_CONCRETE".to_string(), vec![("name", Value::Text("concrete".to_string()))]);
    let mat_gypsum = ids.next();
    push_entity(&mut doc, mat_gypsum, "Material", "M_GYPSUM".to_string(), vec![("name", Value::Text("gypsum".to_string()))]);

    // Shared wall types (WT_INT = 0.20 m, WT_PART = 0.12 m, WT_EXT = 0.30 m).
    let wt_int = ids.next();
    push_entity(
        &mut doc,
        wt_int,
        "WallType",
        "WT_INT".to_string(),
        vec![
            ("layer_thickness", Value::List(vec![num(0.20)])),
            ("layer_material", Value::List(vec![Value::Ref(mat_concrete)])),
        ],
    );
    let wt_part = ids.next();
    push_entity(
        &mut doc,
        wt_part,
        "WallType",
        "WT_PART".to_string(),
        vec![
            ("layer_thickness", Value::List(vec![num(0.12)])),
            ("layer_material", Value::List(vec![Value::Ref(mat_gypsum)])),
        ],
    );
    let wt_thick = ids.next();
    push_entity(
        &mut doc,
        wt_thick,
        "WallType",
        "WT_THICK".to_string(),
        vec![
            ("layer_thickness", Value::List(vec![num(0.30)])),
            ("layer_material", Value::List(vec![Value::Ref(mat_concrete)])),
        ],
    );

    let bldg_w = (BAYS_X_PER_FLOOR as f64) * BAY_X;
    let bldg_d = (BAYS_Y_PER_FLOOR as f64) * BAY_Y;

    let mut levels_by_bldg: Vec<Vec<EntityId>> = Vec::with_capacity(num_bldgs);
    let mut bldg_origins: Vec<(f64, f64)> = Vec::with_capacity(num_bldgs);
    for b in 0..num_bldgs {
        let floors_here = (total_floors - b * FLOORS_PER_BLDG).min(FLOORS_PER_BLDG);
        let col = b % BLDG_COLS;
        let row = b / BLDG_COLS;
        let bx0 = (col as f64) * (bldg_w + BLDG_GAP_X);
        let by0 = (row as f64) * (bldg_d + BLDG_GAP_Y);
        bldg_origins.push((bx0, by0));

        // Create floors_here + 1 levels so top columns and ceiling beams have valid top level.
        let mut lvls = Vec::with_capacity(floors_here + 1);
        for f in 0..=floors_here {
            let lid = ids.next();
            push_entity(
                &mut doc,
                lid,
                "Level",
                format!("L_b{b}_f{f}"),
                vec![("elevation", num((f as f64) * FLOOR_H))],
            );
            lvls.push(lid);
        }
        levels_by_bldg.push(lvls);
    }

    let mut edit_wall_id: Option<EntityId> = None;
    let edit_bldg = 0usize;
    let edit_floor = (levels_by_bldg[0].len().saturating_sub(2)) / 2;
    let edit_level_id = levels_by_bldg[edit_bldg][edit_floor];
    let edit_level_new_elev = (edit_floor as f64) * FLOOR_H + 0.15;

    let mut bounds = [f64::INFINITY, f64::INFINITY, 0.0, f64::NEG_INFINITY, f64::NEG_INFINITY, 0.0];
    let mut created_modules = 0usize;

    'outer: for b in 0..num_bldgs {
        let (bx0, by0) = bldg_origins[b];
        let floors_here = levels_by_bldg[b].len() - 1;
        for f in 0..floors_here {
            let lvl = levels_by_bldg[b][f];
            let lvl_top = levels_by_bldg[b][f + 1];
            let z0 = (f as f64) * FLOOR_H;
            let z_top = ((f + 1) as f64) * FLOOR_H;
            bounds[2] = bounds[2].min(z0);
            bounds[5] = bounds[5].max(z_top);

            for by in 0..BAYS_Y_PER_FLOOR {
                for bx in 0..BAYS_X_PER_FLOOR {
                    if created_modules >= modules {
                        break 'outer;
                    }
                    let ox = bx0 + (bx as f64) * BAY_X;
                    let oy = by0 + (by as f64) * BAY_Y;
                    bounds[0] = bounds[0].min(ox);
                    bounds[1] = bounds[1].min(oy);
                    bounds[3] = bounds[3].max(ox + BAY_X);
                    bounds[4] = bounds[4].max(oy + BAY_Y);

                    let m = created_modules;

                    // 1. Wall along X with 1 door opening (32 tris).
                    let wx = ids.next();
                    push_entity(
                        &mut doc,
                        wx,
                        "Wall",
                        format!("wx{m}"),
                        vec![
                            ("level", r(lvl)),
                            ("type", r(wt_int)),
                            ("x1", num(ox)),
                            ("y1", num(oy)),
                            ("x2", num(ox + BAY_X)),
                            ("y2", num(oy)),
                            ("height", num(WALL_H)),
                        ],
                    );
                    let door = ids.next();
                    push_entity(
                        &mut doc,
                        door,
                        "Opening",
                        format!("od{m}"),
                        vec![
                            ("host", r(wx)),
                            ("kind", Value::Text("door".to_string())),
                            ("offset", num(2.0)),
                            ("width", num(1.0)),
                            ("sill", num(0.0)),
                            ("height", num(2.1)),
                        ],
                    );
                    if b == edit_bldg && f == edit_floor && bx == 2 && by == 2 {
                        edit_wall_id = Some(wx);
                    }
                    if edit_wall_id.is_none() {
                        edit_wall_id = Some(wx);
                    }

                    // 2. Wall along Y with 1 window opening (32 tris).
                    let wy = ids.next();
                    push_entity(
                        &mut doc,
                        wy,
                        "Wall",
                        format!("wy{m}"),
                        vec![
                            ("level", r(lvl)),
                            ("type", r(wt_int)),
                            ("x1", num(ox)),
                            ("y1", num(oy)),
                            ("x2", num(ox)),
                            ("y2", num(oy + BAY_Y)),
                            ("height", num(WALL_H)),
                        ],
                    );
                    let win = ids.next();
                    push_entity(
                        &mut doc,
                        win,
                        "Opening",
                        format!("ow{m}"),
                        vec![
                            ("host", r(wy)),
                            ("kind", Value::Text("window".to_string())),
                            ("offset", num(1.5)),
                            ("width", num(1.6)),
                            ("sill", num(0.9)),
                            ("height", num(1.4)),
                        ],
                    );

                    // 3. Interior partition wall T-joined into `wy` (12 tris).
                    let wp = ids.next();
                    push_entity(
                        &mut doc,
                        wp,
                        "Wall",
                        format!("wp{m}"),
                        vec![
                            ("level", r(lvl)),
                            ("type", r(wt_part)),
                            ("x1", num(ox)),
                            ("y1", num(oy + 2.5)),
                            ("x2", num(ox + 3.0)),
                            ("y2", num(oy + 2.5)),
                            ("height", num(WALL_H)),
                        ],
                    );

                    // 4. Bay floor slab (12 tris).
                    let slab = ids.next();
                    push_entity(
                        &mut doc,
                        slab,
                        "Slab",
                        format!("s{m}"),
                        vec![
                            ("level", r(lvl)),
                            ("thickness", num(SLAB_T)),
                            (
                                "boundary",
                                Value::List(vec![
                                    num(ox),
                                    num(oy),
                                    num(ox + BAY_X),
                                    num(oy),
                                    num(ox + BAY_X),
                                    num(oy + BAY_Y),
                                    num(ox),
                                    num(oy + BAY_Y),
                                ]),
                            ),
                        ],
                    );

                    // 5-6. Two structural columns (2 x 12 = 24 tris).
                    let c1 = ids.next();
                    push_entity(
                        &mut doc,
                        c1,
                        "Column",
                        format!("c1_{m}"),
                        vec![
                            ("x", num(ox + 0.3)),
                            ("y", num(oy + 0.3)),
                            ("base", r(lvl)),
                            ("top", r(lvl_top)),
                            ("section_b", num(0.4)),
                            ("section_h", num(0.4)),
                        ],
                    );
                    let c2 = ids.next();
                    push_entity(
                        &mut doc,
                        c2,
                        "Column",
                        format!("c2_{m}"),
                        vec![
                            ("x", num(ox + BAY_X - 0.3)),
                            ("y", num(oy + BAY_Y - 0.3)),
                            ("base", r(lvl)),
                            ("top", r(lvl_top)),
                            ("section_b", num(0.4)),
                            ("section_h", num(0.4)),
                        ],
                    );

                    // 7-8. Two structural beams supporting the level above (2 x 12 = 24 tris).
                    let b1 = ids.next();
                    push_entity(
                        &mut doc,
                        b1,
                        "Beam",
                        format!("b1_{m}"),
                        vec![
                            ("level", r(lvl_top)),
                            ("x1", num(ox)),
                            ("y1", num(oy)),
                            ("x2", num(ox + BAY_X)),
                            ("y2", num(oy)),
                            ("section_b", num(0.3)),
                            ("section_h", num(0.4)),
                            ("z_offset", num(SLAB_T)),
                        ],
                    );
                    let b2 = ids.next();
                    push_entity(
                        &mut doc,
                        b2,
                        "Beam",
                        format!("b2_{m}"),
                        vec![
                            ("level", r(lvl_top)),
                            ("x1", num(ox)),
                            ("y1", num(oy)),
                            ("x2", num(ox)),
                            ("y2", num(oy + BAY_Y)),
                            ("section_b", num(0.3)),
                            ("section_h", num(0.4)),
                            ("z_offset", num(SLAB_T)),
                        ],
                    );

                    // 9. Round HVAC return duct (16-gon prism = 60 tris).
                    let p0 = ids.next();
                    push_entity(
                        &mut doc,
                        p0,
                        "Port",
                        format!("p0_{m}"),
                        vec![("x", num(ox + 0.5)), ("y", num(oy + 1.2)), ("z", num(z0 + 2.95))],
                    );
                    let p1 = ids.next();
                    push_entity(
                        &mut doc,
                        p1,
                        "Port",
                        format!("p1_{m}"),
                        vec![("x", num(ox + 5.5)), ("y", num(oy + 1.2)), ("z", num(z0 + 2.95))],
                    );
                    let d1 = ids.next();
                    push_entity(
                        &mut doc,
                        d1,
                        "Segment",
                        format!("dr{m}"),
                        vec![
                            ("from", r(p0)),
                            ("to", r(p1)),
                            ("shape", Value::Text("round".to_string())),
                            ("diameter", num(0.35)),
                        ],
                    );

                    // 10. Rectangular HVAC supply duct (12 tris).
                    let p2 = ids.next();
                    push_entity(
                        &mut doc,
                        p2,
                        "Port",
                        format!("p2_{m}"),
                        vec![("x", num(ox + 0.5)), ("y", num(oy + 3.8)), ("z", num(z0 + 2.95))],
                    );
                    let p3 = ids.next();
                    push_entity(
                        &mut doc,
                        p3,
                        "Port",
                        format!("p3_{m}"),
                        vec![("x", num(ox + 5.5)), ("y", num(oy + 3.8)), ("z", num(z0 + 2.95))],
                    );
                    let d2 = ids.next();
                    push_entity(
                        &mut doc,
                        d2,
                        "Segment",
                        format!("ds{m}"),
                        vec![
                            ("from", r(p2)),
                            ("to", r(p3)),
                            ("shape", Value::Text("rect".to_string())),
                            ("width", num(0.45)),
                            ("height", num(0.25)),
                        ],
                    );

                    created_modules += 1;
                }
            }
        }
    }

    Corpus {
        doc,
        target_elements,
        planned_elements: created_modules * ELEMENTS_PER_MODULE,
        edit_wall_id: edit_wall_id.expect("at least one wall generated"),
        thick_wall_type_id: wt_thick,
        edit_level_id,
        edit_level_new_elev,
        bounds,
    }
}

/// Builds a triangle SAH BVH over all triangles currently in `scene`.
pub fn build_triangle_bvh(scene: &RenderScene) -> Bvh {
    let pos = scene.positions();
    let idx = scene.indices();
    let mut tris: Vec<Triangle> = Vec::with_capacity(idx.len() / 3);
    for tri in idx.chunks_exact(3) {
        let p = |vi: u32| {
            let b = (vi as usize) * 3;
            [pos[b] as f64, pos[b + 1] as f64, pos[b + 2] as f64]
        };
        tris.push([p(tri[0]), p(tri[1]), p(tri[2])]);
    }
    Bvh::build(&tris)
}

/// Deterministic orbit camera and moving section box for frame `frame` of `total_frames`.
pub fn orbit_camera_and_section_box(
    bounds: [f64; 6],
    frame: usize,
    total_frames: usize,
) -> (Camera, Option<[f64; 6]>) {
    let cx = 0.5 * (bounds[0] + bounds[3]);
    let cy = 0.5 * (bounds[1] + bounds[4]);
    let cz = 0.5 * (bounds[2] + bounds[5]);
    let rx = (bounds[3] - bounds[0]).max(10.0) * 0.5;
    let ry = (bounds[4] - bounds[1]).max(10.0) * 0.5;
    let rz = (bounds[5] - bounds[2]).max(3.5) * 0.5;
    let radius = rx.max(ry).max(rz) * 1.6;

    let t = (frame as f64) / (total_frames.max(1) as f64);
    let angle = t * std::f64::consts::TAU;
    let elev = 0.35 + 0.25 * (t * std::f64::consts::TAU * 2.0).sin();
    let eye = [
        cx + radius * angle.cos() * elev.cos(),
        cy + radius * angle.sin() * elev.cos(),
        cz + radius * elev.sin().max(0.15),
    ];
    let cam = Camera::new(eye, [cx, cy, cz]);

    // First half orbits with full view; second half sweeps a live section box across the campus.
    let section_box = if frame < total_frames / 2 {
        None
    } else {
        let s = ((frame - total_frames / 2) as f64) / ((total_frames / 2).max(1) as f64);
        let cut_z = bounds[2] + (bounds[5] - bounds[2]) * (0.25 + 0.65 * s);
        let cut_x = bounds[0] + (bounds[3] - bounds[0]) * (0.35 + 0.55 * (1.0 - s));
        Some([bounds[0] - 1.0, bounds[1] - 1.0, bounds[2] - 1.0, cut_x, bounds[4] + 1.0, cut_z])
    };
    (cam, section_box)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_model::Session;

    #[test]
    fn generator_is_deterministic_and_hits_triangle_target_per_element() {
        let a = generate(200);
        let b = generate(200);
        assert_eq!(a.doc.content_hash(), b.doc.content_hash());
        assert!(a.planned_elements >= 200);

        let session = Session::from_document(&a.doc);
        let mut scene = RenderScene::new();
        for (_, id) in session.solid_ids() {
            if let Some(e) = session.document().get(*id) {
                if e.kind == "Opening" {
                    continue;
                }
            }
            if let Some(m) = session.mesh_by_id(*id) {
                scene.set_mesh(*id, &m.positions, &m.triangles);
            }
        }
        scene.flush();
        let elems = scene.instance_mesh().len();
        let tris = scene.indices().len() / 3;
        assert!(elems >= 200, "got {elems} elements");
        // >= 20 triangles per element guarantees >= 2,000,000 tris at N = 100,000.
        assert!(tris >= 20 * elems, "got only {tris} tris for {elems} elements");
    }
}
