//! PNG rendering helper supporting `datetime`, `phase`, `option`, and active `ModelLink`s.

use std::collections::{BTreeSet, HashMap};

use bim_cli::project::Project;
use bim_cli::render::{render_png as cli_render_png, PngRenderParams};
use bim_doc::{Document, EntityId, Value};
use bim_model::Session;
use bim_render::gpu::{
    encode_rgb_png, render_scene, Camera, RenderOptions, RenderQuality, RenderStyle,
};
use bim_render::{
    hatch_pattern_id, EntityMeta, MaterialUniform, RenderScene, VisibilityFilter, WallLayerCap,
    ENTITY_FLAG_PHASE_DEMOLISHED,
};
use bim_schema::kind_discipline;

use crate::project;

/// Renders a 3D PNG view via `bim-render`, delegating directly to [`bim_cli::render::render_png`]
/// when no phase, design option, or `ModelLink` filtering is needed.
pub fn render_png_with_phase_option(
    project: &Project,
    params: PngRenderParams,
    phase_id: Option<EntityId>,
    option_id: Option<EntityId>,
) -> Result<(Vec<u8>, u32, u32), String> {
    let has_links = project.doc.entities().any(|e| e.kind == "ModelLink");
    if phase_id.is_none() && option_id.is_none() && !has_links {
        return cli_render_png(project, params);
    }

    if params.width == 0 || params.height == 0 || params.width > 8192 || params.height > 8192 {
        return Err(format!("dimensions must be in 1..=8192, got {}x{}", params.width, params.height));
    }
    let style = match params.style.as_str() {
        "realistic" => RenderStyle::Realistic,
        "clay" => RenderStyle::Clay,
        "technical" => RenderStyle::Technical,
        other => return Err(format!("unknown style `{other}` (expected realistic|clay|technical)")),
    };
    let quality = match params.quality.as_str() {
        "interactive" => RenderQuality::Interactive,
        "presentation" => RenderQuality::Presentation,
        other => return Err(format!("unknown quality `{other}` (expected interactive|presentation)")),
    };

    let session = Session::from_document_with_kinds(&project.doc, &project.kinds);
    let mut model = session.model();
    project::mount_doc_links(&project.doc, &project.dir, &mut model, None)?;
    let model = model.filter_phase_option(phase_id, option_id);

    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for el in &model.elements {
        if el.mesh.triangles.is_empty() {
            continue;
        }
        for p in &el.mesh.positions {
            bmin[0] = bmin[0].min(p.x);
            bmin[1] = bmin[1].min(p.y);
            bmin[2] = bmin[2].min(p.z);
            bmax[0] = bmax[0].max(p.x);
            bmax[1] = bmax[1].max(p.y);
            bmax[2] = bmax[2].max(p.z);
        }
    }
    if !bmin[0].is_finite() {
        bmin = [0.0, 0.0, 0.0];
        bmax = [6.0, 6.0, 3.0];
    }
    let center = [
        0.5 * (bmin[0] + bmax[0]),
        0.5 * (bmin[1] + bmax[1]),
        0.5 * (bmin[2] + bmax[2]),
    ];
    let extent = ((bmax[0] - bmin[0]).powi(2) + (bmax[1] - bmin[1]).powi(2) + (bmax[2] - bmin[2]).powi(2))
        .sqrt()
        .max(2.0);
    let dist = extent * 1.35;

    let target = params.target.unwrap_or(center);
    let eye = params.eye.unwrap_or_else(|| match params.view.to_ascii_lowercase().as_str() {
        "elevation:n" | "north" => [target[0], target[1] + dist, target[2]],
        "elevation:s" | "south" => [target[0], target[1] - dist, target[2]],
        "elevation:e" | "east" => [target[0] + dist, target[1], target[2]],
        "elevation:w" | "west" => [target[0] - dist, target[1], target[2]],
        "top" => [target[0], target[1] - 0.05 * dist, target[2] + dist],
        _ => [target[0] + 0.75 * dist, target[1] - 0.75 * dist, target[2] + 0.65 * dist],
    });

    let dx = target[0] - eye[0];
    let dy = target[1] - eye[1];
    let dz = target[2] - eye[2];
    let d = (dx * dx + dy * dy + dz * dz).sqrt();
    if !d.is_finite() || d < 1e-9 {
        return Err("`eye` and `target` must be distinct points".to_string());
    }
    if (dx * dx + dy * dy).sqrt() <= d * 1e-9 {
        return Err("view direction must not be parallel to +z".to_string());
    }

    let vis_filter = VisibilityFilter {
        disciplines: params.disciplines,
        hide_kinds: params.hide_kinds,
        hide_levels: BTreeSet::new(),
    };
    let mut mats: Vec<bim_model::MaterialDef> = model.materials.clone();
    let mut scene = RenderScene::new();
    if !vis_filter.is_empty() {
        scene.set_visibility(vis_filter.clone());
    }
    let wall_layer_counts: HashMap<EntityId, usize> = if params.section_box.is_some() {
        model.walls.iter().map(|w| (w.id, w.layers.len())).collect()
    } else {
        HashMap::new()
    };

    let mut has_site_terrain = false;
    for el in &model.elements {
        if el.mesh.triangles.is_empty() {
            continue;
        }
        if el.kind == "Site" {
            has_site_terrain = true;
        }
        let origin_id = model.element_origins.get(&el.id).copied().unwrap_or(el.id);
        let meta = EntityMeta {
            discipline: kind_discipline(&el.kind).name().to_string(),
            kind: el.kind.clone(),
            level: element_level(&project.doc, origin_id).map(|lid| project.name(lid)),
        };
        let visible = vis_filter.is_visible(&meta);
        scene.set_mesh_with_materials(
            el.id,
            &el.mesh.positions,
            &el.mesh.triangles,
            &el.mesh.material_ids,
            meta,
        );
        if let Some(pid) = phase_id {
            if model.lifecycle.is_demolished_in_phase(el.id, pid) {
                scene.set_entity_flags(el.id, ENTITY_FLAG_PHASE_DEMOLISHED);
            }
        }
        if let Some(sbox) = params.section_box {
            if visible
                && el.kind == "Wall"
                && wall_layer_counts.get(&el.id).copied().unwrap_or(0) > 1
            {
                let (mut ebmin, mut ebmax) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                for p in &el.mesh.positions {
                    ebmin[0] = ebmin[0].min(p.x);
                    ebmin[1] = ebmin[1].min(p.y);
                    ebmin[2] = ebmin[2].min(p.z);
                    ebmax[0] = ebmax[0].max(p.x);
                    ebmax[1] = ebmax[1].max(p.y);
                    ebmax[2] = ebmax[2].max(p.z);
                }
                if aabb_intersects_section_box_plane(&ebmin, &ebmax, &sbox) {
                    if let Some(layers) = session.wall_layers_by_id(el.id) {
                        let mut caps = Vec::with_capacity(layers.len());
                        for ls in layers.iter() {
                            if ls.thickness <= 0.0
                                || ls.mesh.triangles.is_empty()
                                || ls.material.transmission > 0.0
                                || ls.material.base_color[3] < 1.0
                            {
                                continue;
                            }
                            let mat_id = mats
                                .iter()
                                .position(|d| d == &ls.material)
                                .unwrap_or_else(|| {
                                    mats.push(ls.material.clone());
                                    mats.len() - 1
                                }) as u32;
                            caps.push(WallLayerCap {
                                material_id: mat_id,
                                positions: ls.mesh.positions.clone(),
                                triangles: ls.mesh.triangles.clone(),
                            });
                        }
                        if !caps.is_empty() {
                            scene.set_wall_layer_caps(el.id, caps);
                        }
                    }
                }
            }
        }
    }

    let mat_uniforms: Vec<MaterialUniform> = mats
        .iter()
        .map(|m| {
            let texture_scale = if m.texture_scale.is_finite() && m.texture_scale > 0.0 {
                m.texture_scale as f32
            } else {
                1.0
            };
            MaterialUniform {
                base_color: m.base_color,
                roughness: m.roughness,
                metallic: m.metallic,
                transmission: m.transmission,
                hatch: hatch_pattern_id(&m.hatch_pattern) as f32,
                texture_id: m.texture.id() as f32,
                texture_scale,
                _pad: [0.0, 0.0],
            }
        })
        .collect();
    let cut_colors: Vec<[f32; 4]> = mats.iter().map(|m| m.cut_color).collect();
    scene.set_materials(&mat_uniforms);
    scene.set_cut_colors(&cut_colors);
    scene.flush();

    let mut camera = Camera::new(eye, target);
    if let Some(deg) = params.fov {
        camera.fovy_deg = deg;
    }
    camera.ortho_height = params.ortho_height;
    let opts = RenderOptions {
        width: params.width,
        height: params.height,
        camera,
        section_box: params.section_box,
        ssao: params.ssao,
        sun: params.sun,
        style,
        quality,
        has_site_terrain,
    };
    let rendered = render_scene(&scene, &opts).map_err(|e| e.to_string())?;
    let png = encode_rgb_png(rendered.width, rendered.height, &rendered.color_rgb)
        .map_err(|e| e.to_string())?;
    Ok((png, rendered.width, rendered.height))
}

fn aabb_intersects_section_box_plane(min: &[f64; 3], max: &[f64; 3], b: &[f64; 6]) -> bool {
    if !min[0].is_finite() {
        return false;
    }
    let eps = 1e-5;
    if max[0] < b[0] - eps
        || min[0] > b[3] + eps
        || max[1] < b[1] - eps
        || min[1] > b[4] + eps
        || max[2] < b[2] - eps
        || min[2] > b[5] + eps
    {
        return false;
    }
    (min[0] < b[0] - eps && max[0] > b[0] + eps)
        || (min[0] < b[3] - eps && max[0] > b[3] + eps)
        || (min[1] < b[1] - eps && max[1] > b[1] + eps)
        || (min[1] < b[4] - eps && max[1] > b[4] + eps)
        || (min[2] < b[2] - eps && max[2] > b[2] + eps)
        || (min[2] < b[5] - eps && max[2] > b[5] + eps)
}

fn element_level(doc: &Document, id: EntityId) -> Option<EntityId> {
    let mut cur = doc.get(id)?;
    for _ in 0..4 {
        for key in ["level", "base"] {
            if let Some(Value::Ref(lid)) = cur.props.get(key) {
                if doc.get(*lid).is_some_and(|e| e.kind == "Level") {
                    return Some(*lid);
                }
            }
        }
        let parent = match cur.kind.as_str() {
            "Opening" | "Foundation" | "SlabOpening" => cur.props.get("host"),
            "RoofPlane" => cur.props.get("roof"),
            "StairFlight" | "StairLanding" | "Railing" => cur.props.get("stair"),
            _ => None,
        };
        match parent {
            Some(Value::Ref(pid)) => {
                let Some(next) = doc.get(*pid) else { break };
                cur = next;
            }
            _ => break,
        }
    }
    None
}
