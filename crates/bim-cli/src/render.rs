//! `bim render <dir> --eye x,y,z --target x,y,z --size WxH [--out f.png] [--section-box x0,y0,z0,x1,y1,z1] [--ids ids.png] [--no-ssao] [--pick px,py]`.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_doc::{Document, EntityId, Value};
use bim_model::Session;
use bim_render::gpu::{
    encode_rgb_png, render_scene, Camera, RenderOptions, RenderQuality, RenderStyle,
};
use bim_render::{
    hatch_pattern_id, EntityMeta, MaterialUniform, RenderScene, VisibilityFilter, WallLayerCap,
    ENTITY_FLAG_PHASE_DEMOLISHED,
};
use bim_schema::{kind_discipline, Discipline};

use crate::geometry::write_atomically;
use crate::project::Project;
use crate::CliError;

const FORM: &str = "render <dir> (--preset <sw|se|ne|nw|aerial|front|rear|left|right|fit> | --eye x,y,z --target x,y,z) --size WxH [--out f.png] [--ids ids.png] [--pick px,py] [--section-box x0,y0,z0,x1,y1,z1] [--fov <deg>] [--ortho <height_m>] [--sun <az_deg>,<el_deg>] [--datetime <ISO8601>] [--style realistic|clay|technical] [--quality interactive|presentation] [--phase <p>] [--option <o>] [--link-root <dir>] [--discipline <list>] [--hide-kinds <list>] [--no-ssao]";

/// Computes the world-space AABB of `model`, excluding `Site` terrain skirts (falling back to
/// all elements when only `Site` exists, and a default box when the model is empty).
pub fn building_bounds(model: &bim_model::Model) -> ([f64; 3], [f64; 3]) {
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    let mut all_min = [f64::INFINITY; 3];
    let mut all_max = [f64::NEG_INFINITY; 3];
    for el in &model.elements {
        if el.mesh.triangles.is_empty() {
            continue;
        }
        let is_site = el.kind == "Site";
        for p in &el.mesh.positions {
            all_min[0] = all_min[0].min(p.x);
            all_min[1] = all_min[1].min(p.y);
            all_min[2] = all_min[2].min(p.z);
            all_max[0] = all_max[0].max(p.x);
            all_max[1] = all_max[1].max(p.y);
            all_max[2] = all_max[2].max(p.z);
            if !is_site {
                bmin[0] = bmin[0].min(p.x);
                bmin[1] = bmin[1].min(p.y);
                bmin[2] = bmin[2].min(p.z);
                bmax[0] = bmax[0].max(p.x);
                bmax[1] = bmax[1].max(p.y);
                bmax[2] = bmax[2].max(p.z);
            }
        }
    }
    if bmin[0].is_finite() {
        (bmin, bmax)
    } else if all_min[0].is_finite() {
        (all_min, all_max)
    } else {
        ([0.0, 0.0, 0.0], [6.0, 6.0, 3.0])
    }
}

/// Executes `bim render`.
pub(crate) fn render(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let usage = |what: String| CliError::Usage(format!("`bim {FORM}`: {what}"));

    let mut dir: Option<&OsString> = None;
    let mut preset_arg: Option<&OsString> = None;
    let mut eye_arg: Option<&OsString> = None;
    let mut target_arg: Option<&OsString> = None;
    let mut size_arg: Option<&OsString> = None;
    let mut out_path: Option<&OsString> = None;
    let mut ids_path: Option<&OsString> = None;
    let mut section_arg: Option<&OsString> = None;
    let mut pick_arg: Option<&OsString> = None;
    let mut fov_arg: Option<&OsString> = None;
    let mut ortho_arg: Option<&OsString> = None;
    let mut sun_arg: Option<&OsString> = None;
    let mut datetime_arg: Option<&OsString> = None;
    let mut style_arg: Option<&OsString> = None;
    let mut quality_arg: Option<&OsString> = None;
    let mut discipline_arg: Option<&OsString> = None;
    let mut hide_kinds_arg: Option<&OsString> = None;
    let mut phase_arg: Option<&OsString> = None;
    let mut option_arg: Option<&OsString> = None;
    let mut link_root_arg: Option<&OsString> = None;
    let mut no_ssao = false;

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--preset") => set_once(&mut preset_arg, it.next(), "--preset", &usage)?,
            Some("--eye") => set_once(&mut eye_arg, it.next(), "--eye", &usage)?,
            Some("--target") => set_once(&mut target_arg, it.next(), "--target", &usage)?,
            Some("--size") => set_once(&mut size_arg, it.next(), "--size", &usage)?,
            Some("--out") => set_once(&mut out_path, it.next(), "--out", &usage)?,
            Some("--ids") => set_once(&mut ids_path, it.next(), "--ids", &usage)?,
            Some("--section-box") => set_once(&mut section_arg, it.next(), "--section-box", &usage)?,
            Some("--pick") => set_once(&mut pick_arg, it.next(), "--pick", &usage)?,
            Some("--fov") => set_once(&mut fov_arg, it.next(), "--fov", &usage)?,
            Some("--ortho") => set_once(&mut ortho_arg, it.next(), "--ortho", &usage)?,
            Some("--sun") => set_once(&mut sun_arg, it.next(), "--sun", &usage)?,
            Some("--datetime") => set_once(&mut datetime_arg, it.next(), "--datetime", &usage)?,
            Some("--style") => set_once(&mut style_arg, it.next(), "--style", &usage)?,
            Some("--quality") => set_once(&mut quality_arg, it.next(), "--quality", &usage)?,
            Some("--phase") => set_once(&mut phase_arg, it.next(), "--phase", &usage)?,
            Some("--option") => set_once(&mut option_arg, it.next(), "--option", &usage)?,
            Some("--link-root") => set_once(&mut link_root_arg, it.next(), "--link-root", &usage)?,
            Some("--discipline") => set_once(&mut discipline_arg, it.next(), "--discipline", &usage)?,
            Some("--hide-kinds") => set_once(&mut hide_kinds_arg, it.next(), "--hide-kinds", &usage)?,
            Some("--no-ssao") => {
                if no_ssao {
                    return Err(usage("`--no-ssao` given twice".into()));
                }
                no_ssao = true;
            }
            Some(s) if s.starts_with("--") => {
                return Err(usage(format!("unknown option `{s}`")));
            }
            _ => {
                if dir.is_some() {
                    return Err(usage("takes one directory operand".into()));
                }
                dir = Some(arg);
            }
        }
    }

    let dir = dir.ok_or_else(|| usage("missing <dir>".into()))?;
    let preset = match preset_arg {
        Some(v) => {
            let s = v.to_str().ok_or_else(|| usage("`--preset` is not valid UTF-8".into()))?;
            Some(s.parse::<bim_render::camera::CameraPreset>().map_err(&usage)?)
        }
        None => None,
    };
    let eye_opt = match eye_arg {
        Some(v) => Some(parse_vec3(v, "--eye", &usage)?),
        None if preset.is_some() => None,
        None => return Err(usage("`--eye` is required (or pass `--preset`)".into())),
    };
    let target_opt = match target_arg {
        Some(v) => Some(parse_vec3(v, "--target", &usage)?),
        None if preset.is_some() => None,
        None => return Err(usage("`--target` is required (or pass `--preset`)".into())),
    };
    let (width, height) = parse_size(
        size_arg.ok_or_else(|| usage("`--size` is required".into()))?,
        &usage,
    )?;
    let section_box = match section_arg {
        Some(v) => Some(parse_section_box(v, &usage)?),
        None => None,
    };
    let pick = match pick_arg {
        Some(v) => Some(parse_pick(v, width, height, &usage)?),
        None => None,
    };
    let fov = match fov_arg {
        Some(v) => {
            let [deg] = parse_f64_tuple::<1>(v, "--fov", &usage)?;
            if !(deg > 0.0 && deg < 180.0) {
                return Err(usage("`--fov` must be in (0, 180)".into()));
            }
            Some(deg)
        }
        None => None,
    };
    let ortho_height = match ortho_arg {
        Some(v) => {
            let [h] = parse_f64_tuple::<1>(v, "--ortho", &usage)?;
            if h <= 0.0 {
                return Err(usage("`--ortho` height must be positive".into()));
            }
            Some(h)
        }
        None => None,
    };
    if sun_arg.is_some() && datetime_arg.is_some() {
        return Err(usage("`--sun` and `--datetime` are mutually exclusive".into()));
    }
    let sun_override = match sun_arg {
        Some(v) => Some(parse_f64_tuple::<2>(v, "--sun", &usage)?),
        None => None,
    };
    let datetime_str = match datetime_arg {
        Some(v) => {
            let s = v
                .to_str()
                .ok_or_else(|| usage("`--datetime` value is not valid UTF-8".into()))?;
            bim_render::solar::parse_iso8601_unix_secs(s)
                .map_err(|e| usage(format!("invalid `--datetime`: {e}")))?;
            Some(s)
        }
        None => None,
    };
    let style = match style_arg {
        Some(v) => {
            let s = v.to_str().ok_or_else(|| usage("`--style` is not valid UTF-8".into()))?;
            match s {
                "realistic" => RenderStyle::Realistic,
                "clay" => RenderStyle::Clay,
                "technical" => RenderStyle::Technical,
                _ => return Err(usage(format!("`--style` expects realistic|clay|technical, got `{s}`"))),
            }
        }
        None => RenderStyle::Realistic,
    };
    let quality = match quality_arg {
        Some(v) => {
            let q = v.to_str().ok_or_else(|| usage("`--quality` is not valid UTF-8".into()))?;
            match q {
                "interactive" => RenderQuality::Interactive,
                "presentation" => RenderQuality::Presentation,
                _ => return Err(usage(format!("`--quality` expects interactive|presentation, got `{q}`"))),
            }
        }
        None => RenderQuality::Presentation,
    };
    let disciplines = match discipline_arg {
        Some(v) => {
            let s = v.to_str().ok_or_else(|| usage("`--discipline` is not valid UTF-8".into()))?;
            let mut set = BTreeSet::new();
            for part in s.split(',') {
                let item = part.trim();
                let Some(d) = Discipline::parse(item) else {
                    return Err(usage(format!("unknown discipline `{item}`")));
                };
                set.insert(d.name().to_string());
            }
            if set.is_empty() {
                return Err(usage("`--discipline` list must not be empty".into()));
            }
            Some(set)
        }
        None => None,
    };
    let hide_kinds = match hide_kinds_arg {
        Some(v) => {
            let s = v.to_str().ok_or_else(|| usage("`--hide-kinds` is not valid UTF-8".into()))?;
            let mut set = BTreeSet::new();
            for part in s.split(',') {
                let item = part.trim();
                if item.is_empty() {
                    return Err(usage("`--hide-kinds` contains an empty entry".into()));
                }
                set.insert(item.to_string());
            }
            set
        }
        None => BTreeSet::new(),
    };

    if out_path.is_none() && ids_path.is_none() && pick.is_none() {
        return Err(usage("one of `--out`, `--ids`, or `--pick` is required".into()));
    }

    let project = Project::open(Path::new(dir))?;
    let (phase_id, option_id) =
        crate::links::resolve_phase_option(&project.doc, phase_arg, option_arg)?;
    let link_root = link_root_arg.map(Path::new);
    let sun = if let Some(iso) = datetime_str {
        let (lat, lon, tn) = site_geolocation(&project.doc);
        let angles = bim_render::solar::solar_position_iso(iso, lat, lon, tn)
            .map_err(|e| usage(format!("invalid `--datetime`: {e}")))?;
        [angles.azimuth_model_deg, angles.apparent_elevation_deg]
    } else {
        sun_override.unwrap_or([35.0, 45.0])
    };
    let vis_filter = VisibilityFilter {
        disciplines,
        hide_kinds,
        hide_levels: BTreeSet::new(),
    };
    let session = Session::from_document_with_kinds(&project.doc, &project.kinds);
    let mut model = session.model();
    crate::links::mount_project_links(&project, &mut model, link_root)?;
    let model = model.filter_phase_option(phase_id, option_id);
    let (preset_eye, preset_target) = if let Some(p) = preset {
        let (bmin, bmax) = building_bounds(&model);
        let aspect = (width as f64) / (height as f64).max(1.0);
        let fov_deg = fov.unwrap_or(45.0);
        let (e, t) = bim_render::camera::camera_for_bounds(p, bmin, bmax, aspect, fov_deg);
        (Some(e), Some(t))
    } else {
        (None, None)
    };
    let eye = eye_opt.or(preset_eye).ok_or_else(|| usage("`--eye` is required".into()))?;
    let target = target_opt.or(preset_target).ok_or_else(|| usage("`--target` is required".into()))?;
    let dx = target[0] - eye[0];
    let dy = target[1] - eye[1];
    let dz = target[2] - eye[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    if !dist.is_finite() || dist < 1e-9 {
        return Err(usage("`--eye` and `--target` must be distinct points".into()));
    }
    let horiz = (dx * dx + dy * dy).sqrt();
    if horiz <= dist * 1e-9 {
        return Err(usage("view direction must not be parallel to +z".into()));
    }
    let (scene, has_site_terrain) = build_render_scene_from_session(
        &project,
        &session,
        &model,
        &vis_filter,
        section_box,
        phase_id,
        None,
    );

    let mut camera = Camera::new(eye, target);
    if let Some(deg) = fov {
        camera.fovy_deg = deg;
    }
    camera.ortho_height = ortho_height;
    let opts = RenderOptions {
        width,
        height,
        camera,
        section_box,
        ssao: !no_ssao,
        sun,
        style,
        quality,
        has_site_terrain,
    };
    let rendered = render_scene(&scene, &opts).map_err(|e| CliError::Input(e.to_string()))?;

    if let Some(path) = out_path {
        let png = encode_rgb_png(rendered.width, rendered.height, &rendered.color_rgb)
            .map_err(|e| CliError::Input(e.to_string()))?;
        write_atomically(Path::new(path), &png)?;
    }
    if let Some(path) = ids_path {
        let png = encode_rgb_png(rendered.width, rendered.height, &rendered.id_rgb)
            .map_err(|e| CliError::Input(e.to_string()))?;
        write_atomically(Path::new(path), &png)?;
    }
    if let Some((px, py)) = pick {
        if let Some(eid) = rendered.id_at(px, py) {
            let label = model
                .element(eid)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| project.name(eid));
            writeln!(out, "{label}")
                .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
        }
    }
    Ok(0)
}

/// Parameters for programmatic 3D PNG rendering (used by `bim-mcp` `render_view` with `format: "png"`).
#[derive(Debug, Clone)]
pub struct PngRenderParams {
    pub view: String,
    pub eye: Option<[f64; 3]>,
    pub target: Option<[f64; 3]>,
    pub preset: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fov: Option<f64>,
    pub ortho_height: Option<f64>,
    pub sun: [f64; 2],
    pub style: String,
    pub quality: String,
    pub section_box: Option<[f64; 6]>,
    pub disciplines: Option<BTreeSet<String>>,
    pub hide_kinds: BTreeSet<String>,
    pub ssao: bool,
}

/// Renders `project` to an RGB8 PNG byte buffer using the `wgpu` renderer (`bim-render`).
pub fn render_png(project: &Project, params: PngRenderParams) -> Result<(Vec<u8>, u32, u32), String> {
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
    let model = session.model();

    let (bmin, bmax) = building_bounds(&model);
    let aspect = (params.width as f64) / (params.height as f64).max(1.0);
    let fov_deg = params.fov.unwrap_or(45.0);
    let (preset_eye, preset_target) = if let Some(preset_name) = params.preset.as_deref() {
        let preset = preset_name.parse::<bim_render::camera::CameraPreset>()?;
        let (e, t) = bim_render::camera::camera_for_bounds(preset, bmin, bmax, aspect, fov_deg);
        (Some(e), Some(t))
    } else {
        (None, None)
    };
    let center = [
        0.5 * (bmin[0] + bmax[0]),
        0.5 * (bmin[1] + bmax[1]),
        0.5 * (bmin[2] + bmax[2]),
    ];
    let extent = ((bmax[0] - bmin[0]).powi(2) + (bmax[1] - bmin[1]).powi(2) + (bmax[2] - bmin[2]).powi(2))
        .sqrt()
        .max(2.0);
    let dist = extent * 1.35;

    let target = params.target.or(preset_target).unwrap_or(center);
    let eye = params.eye.or(preset_eye).unwrap_or_else(|| match params.view.to_ascii_lowercase().as_str() {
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
    let (scene, has_site_terrain) =
        build_render_scene_from_session(project, &session, &model, &vis_filter, params.section_box, None, None);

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

/// Renders a BCF 3.0 viewpoint snapshot using `bim-render` (`GpuRenderer`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_viewpoint_png(
    project: &Project,
    eye: [f64; 3],
    target: [f64; 3],
    up: [f64; 3],
    fovy_deg: f64,
    ortho_height: Option<f64>,
    width: u32,
    height: u32,
    section_box: Option<[f64; 6]>,
    hidden_entities: Option<&std::collections::HashSet<EntityId>>,
) -> Result<Vec<u8>, String> {
    let session = Session::from_document_with_kinds(&project.doc, &project.kinds);
    let model = session.model();
    let vis_filter = VisibilityFilter::default();
    let (scene, has_site_terrain) = build_render_scene_from_session(
        project,
        &session,
        &model,
        &vis_filter,
        section_box,
        None,
        hidden_entities,
    );
    let mut camera = Camera::new(eye, target);
    camera.up = up;
    camera.fovy_deg = fovy_deg.clamp(1.0, 179.0);
    camera.ortho_height = ortho_height;
    let opts = RenderOptions {
        width: width.clamp(64, 1280),
        height: height.clamp(64, 1280),
        camera,
        section_box,
        ssao: false,
        sun: [35.0, 45.0],
        style: RenderStyle::Realistic,
        quality: RenderQuality::Interactive,
        has_site_terrain,
    };
    let rendered = render_scene(&scene, &opts).map_err(|e| e.to_string())?;
    encode_rgb_png(rendered.width, rendered.height, &rendered.color_rgb).map_err(|e| e.to_string())
}

fn build_render_scene_from_session(
    project: &Project,
    session: &Session,
    model: &bim_model::Model,
    vis_filter: &VisibilityFilter,
    section_box: Option<[f64; 6]>,
    phase_id: Option<EntityId>,
    hidden_entities: Option<&std::collections::HashSet<EntityId>>,
) -> (RenderScene, bool) {
    let mut mats: Vec<bim_model::MaterialDef> = model.materials.clone();
    let mut scene = RenderScene::new();
    if !vis_filter.is_empty() {
        scene.set_visibility(vis_filter.clone());
    }
    let lights = extract_luminaire_lights(&project.doc, model, vis_filter, project);
    scene.set_point_lights(&lights);

    let wall_layer_counts: HashMap<EntityId, usize> = if section_box.is_some() {
        model.walls.iter().map(|w| (w.id, w.layers.len())).collect()
    } else {
        HashMap::new()
    };

    let mut has_site_terrain = false;
    for el in &model.elements {
        if el.mesh.triangles.is_empty() {
            continue;
        }
        let origin_id = model.element_origins.get(&el.id).copied().unwrap_or(el.id);
        if hidden_entities.is_some_and(|h| h.contains(&el.id) || h.contains(&origin_id)) {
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

        // Lazily obtain per-layer WallLayer(i) solids ONLY when --section-box actively cuts a
        // visible multi-layer wall.
        if let Some(sbox) = section_box {
            if visible
                && el.kind == "Wall"
                && wall_layer_counts.get(&el.id).copied().unwrap_or(0) > 1
            {
                let (mut bmin, mut bmax) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                for p in &el.mesh.positions {
                    bmin[0] = bmin[0].min(p.x);
                    bmin[1] = bmin[1].min(p.y);
                    bmin[2] = bmin[2].min(p.z);
                    bmax[0] = bmax[0].max(p.x);
                    bmax[1] = bmax[1].max(p.y);
                    bmax[2] = bmax[2].max(p.z);
                }
                if aabb_intersects_section_box_plane(&bmin, &bmax, &sbox) {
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

    let mat_uniforms: Vec<MaterialUniform> = mats.iter().map(material_uniform_from_def).collect();
    let cut_colors: Vec<[f32; 4]> = mats.iter().map(|m| m.cut_color).collect();
    scene.set_materials(&mat_uniforms);
    scene.set_cut_colors(&cut_colors);
    scene.flush();
    (scene, has_site_terrain)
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

fn material_uniform_from_def(m: &bim_model::material::MaterialDef) -> MaterialUniform {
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
}

fn is_luminaire_entity(doc: &Document, id: EntityId) -> bool {
    let Some(ent) = doc.get(id) else {
        return false;
    };
    if ent.kind != "Furniture" && ent.kind != "Product" {
        return false;
    }
    let check_entity = |e: &bim_doc::Entity| {
        if let Some(Value::Text(tpl)) = e.props.get("geometry_template") {
            if tpl.eq_ignore_ascii_case("luminaire") {
                return true;
            }
        }
        if let Some(Value::Text(cat)) = e.props.get("category") {
            let c = cat.to_ascii_lowercase();
            if c == "lighting" || c.contains("luminaire") {
                return true;
            }
        }
        for key in ["sku", "name", "_name"] {
            if let Some(Value::Text(s)) = e.props.get(key) {
                let lower = s.to_ascii_lowercase();
                if lower.contains("luminaire") || lower.contains("pendant") {
                    return true;
                }
            }
        }
        false
    };
    if check_entity(ent) {
        return true;
    }
    if let Some(Value::Ref(pid)) = ent.props.get("product") {
        if let Some(prod) = doc.get(*pid) {
            return check_entity(prod);
        }
    }
    false
}

fn extract_luminaire_lights(
    doc: &Document,
    model: &bim_model::Model,
    vis_filter: &VisibilityFilter,
    project: &Project,
) -> Vec<[f32; 4]> {
    let mut lights = Vec::new();
    for el in &model.elements {
        if el.mesh.positions.is_empty() || !is_luminaire_entity(doc, el.id) {
            continue;
        }
        let level_id = element_level(doc, el.id);
        let meta = EntityMeta {
            discipline: kind_discipline(&el.kind).name().to_string(),
            kind: el.kind.clone(),
            level: level_id.map(|lid| project.name(lid)),
        };
        if !vis_filter.is_visible(&meta) {
            continue;
        }
        let mut min_p = [f64::INFINITY; 3];
        let mut max_p = [f64::NEG_INFINITY; 3];
        for p in &el.mesh.positions {
            min_p[0] = min_p[0].min(p.x);
            min_p[1] = min_p[1].min(p.y);
            min_p[2] = min_p[2].min(p.z);
            max_p[0] = max_p[0].max(p.x);
            max_p[1] = max_p[1].max(p.y);
            max_p[2] = max_p[2].max(p.z);
        }
        if !min_p[0].is_finite() {
            continue;
        }
        let level_z = level_id
            .and_then(|lid| doc.get(lid))
            .and_then(|le| match le.props.get("elevation") {
                Some(Value::Num(z)) if z.is_finite() => Some(*z),
                _ => None,
            })
            .unwrap_or(min_p[2]);
        let cx = 0.5 * (min_p[0] + max_p[0]);
        let cy = 0.5 * (min_p[1] + max_p[1]);
        // Place ceiling/pendant fills slightly below the diffuser so walls, floors, and ceiling
        // undersides all receive smooth warm light; place low floor/table lamps slightly above.
        let cz = if min_p[2] >= level_z + 0.5 {
            min_p[2] - 0.06
        } else {
            max_p[2] + 0.06
        };
        lights.push([cx as f32, cy as f32, cz as f32, 1.0]);
    }
    lights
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

fn site_geolocation(doc: &Document) -> (f64, f64, f64) {
    let mut sites: Vec<_> = doc.entities().filter(|e| e.kind == "Site").collect();
    sites.sort_by_key(|e| e.id);
    let Some(site) = sites.first() else {
        return (0.0, 0.0, 0.0);
    };
    let num_or_zero = |k: &str| -> f64 {
        match site.props.get(k) {
            Some(Value::Num(v)) if v.is_finite() => *v,
            _ => 0.0,
        }
    };
    let lat = num_or_zero("latitude").clamp(-90.0, 90.0);
    let lon = num_or_zero("longitude").clamp(-180.0, 180.0);
    let tn = num_or_zero("true_north_angle");
    (lat, lon, tn)
}

fn set_once<'a>(
    slot: &mut Option<&'a OsString>,
    val: Option<&'a OsString>,
    flag: &str,
    usage: &impl Fn(String) -> CliError,
) -> Result<(), CliError> {
    let v = val.ok_or_else(|| usage(format!("`{flag}` needs a value")))?;
    if slot.is_some() {
        return Err(usage(format!("`{flag}` given twice")));
    }
    *slot = Some(v);
    Ok(())
}

fn parse_f64_tuple<const N: usize>(
    raw: &OsString,
    flag: &str,
    usage: &impl Fn(String) -> CliError,
) -> Result<[f64; N], CliError> {
    let s = raw
        .to_str()
        .ok_or_else(|| usage(format!("`{flag}` value is not valid UTF-8")))?;
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != N {
        return Err(usage(format!(
            "`{flag}` expects {N} comma-separated numbers, got `{s}`"
        )));
    }
    let mut vals = [0.0f64; N];
    for (i, p) in parts.iter().enumerate() {
        let v: f64 = p
            .parse()
            .map_err(|_| usage(format!("`{flag}` has invalid number `{p}`")))?;
        if !v.is_finite() {
            return Err(usage(format!("`{flag}` values must be finite")));
        }
        vals[i] = v;
    }
    Ok(vals)
}

fn parse_vec3(
    raw: &OsString,
    flag: &str,
    usage: &impl Fn(String) -> CliError,
) -> Result<[f64; 3], CliError> {
    parse_f64_tuple::<3>(raw, flag, usage)
}

fn parse_section_box(
    raw: &OsString,
    usage: &impl Fn(String) -> CliError,
) -> Result<[f64; 6], CliError> {
    let b = parse_f64_tuple::<6>(raw, "--section-box", usage)?;
    if !(b[0] < b[3] && b[1] < b[4] && b[2] < b[5]) {
        return Err(usage(
            "`--section-box` requires x0 < x1, y0 < y1, and z0 < z1".into(),
        ));
    }
    Ok(b)
}

fn parse_size(
    raw: &OsString,
    usage: &impl Fn(String) -> CliError,
) -> Result<(u32, u32), CliError> {
    let s = raw
        .to_str()
        .ok_or_else(|| usage("`--size` value is not valid UTF-8".into()))?;
    let sep = s.find(['x', 'X']).ok_or_else(|| {
        usage(format!("`--size` expects WxH, got `{s}`"))
    })?;
    let ws = &s[..sep];
    let hs = &s[sep + 1..];
    if hs.contains(['x', 'X']) {
        return Err(usage(format!("`--size` expects WxH, got `{s}`")));
    }
    let w: u32 = ws
        .parse()
        .map_err(|_| usage(format!("`--size` has invalid width `{ws}`")))?;
    let h: u32 = hs
        .parse()
        .map_err(|_| usage(format!("`--size` has invalid height `{hs}`")))?;
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err(usage(format!(
            "`--size` dimensions must be in 1..=8192, got {w}x{h}"
        )));
    }
    Ok((w, h))
}

fn parse_pick(
    raw: &OsString,
    width: u32,
    height: u32,
    usage: &impl Fn(String) -> CliError,
) -> Result<(u32, u32), CliError> {
    let s = raw
        .to_str()
        .ok_or_else(|| usage("`--pick` value is not valid UTF-8".into()))?;
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(usage(format!("`--pick` expects px,py, got `{s}`")));
    }
    let px: u32 = parts[0]
        .parse()
        .map_err(|_| usage(format!("`--pick` has invalid x `{}`", parts[0])))?;
    let py: u32 = parts[1]
        .parse()
        .map_err(|_| usage(format!("`--pick` has invalid y `{}`", parts[1])))?;
    if px >= width || py >= height {
        return Err(usage(format!(
            "`--pick` ({px},{py}) is outside {width}x{height}"
        )));
    }
    Ok((px, py))
}
