//! `bim render <dir> --eye x,y,z --target x,y,z --size WxH [--out f.png] [--section-box x0,y0,z0,x1,y1,z1] [--ids ids.png] [--no-ssao] [--pick px,py]`.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_model::Model;
use bim_render::gpu::{encode_rgb_png, render_scene, Camera, RenderOptions};
use bim_render::RenderScene;

use crate::geometry::write_atomically;
use crate::project::Project;
use crate::CliError;

const FORM: &str = "render <dir> --eye x,y,z --target x,y,z --size WxH --out f.png [--section-box x0,y0,z0,x1,y1,z1] [--ids ids.png] [--no-ssao] [--pick px,py]";

/// Executes `bim render`.
pub(crate) fn render(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let usage = |what: String| CliError::Usage(format!("`bim {FORM}`: {what}"));

    let mut dir: Option<&OsString> = None;
    let mut eye_arg: Option<&OsString> = None;
    let mut target_arg: Option<&OsString> = None;
    let mut size_arg: Option<&OsString> = None;
    let mut out_path: Option<&OsString> = None;
    let mut ids_path: Option<&OsString> = None;
    let mut section_arg: Option<&OsString> = None;
    let mut pick_arg: Option<&OsString> = None;
    let mut no_ssao = false;

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--eye") => set_once(&mut eye_arg, it.next(), "--eye", &usage)?,
            Some("--target") => set_once(&mut target_arg, it.next(), "--target", &usage)?,
            Some("--size") => set_once(&mut size_arg, it.next(), "--size", &usage)?,
            Some("--out") => set_once(&mut out_path, it.next(), "--out", &usage)?,
            Some("--ids") => set_once(&mut ids_path, it.next(), "--ids", &usage)?,
            Some("--section-box") => set_once(&mut section_arg, it.next(), "--section-box", &usage)?,
            Some("--pick") => set_once(&mut pick_arg, it.next(), "--pick", &usage)?,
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
    let eye = parse_vec3(
        eye_arg.ok_or_else(|| usage("`--eye` is required".into()))?,
        "--eye",
        &usage,
    )?;
    let target = parse_vec3(
        target_arg.ok_or_else(|| usage("`--target` is required".into()))?,
        "--target",
        &usage,
    )?;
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
    if out_path.is_none() && ids_path.is_none() && pick.is_none() {
        return Err(usage("one of `--out`, `--ids`, or `--pick` is required".into()));
    }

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

    let project = Project::open(Path::new(dir))?;
    let model = Model::compile(&project.doc);

    let mut scene = RenderScene::new();
    for el in &model.elements {
        if el.mesh.triangles.is_empty() {
            continue;
        }
        let solid = el.mesh.to_solid();
        scene.set_entity(el.id, &solid);
    }
    scene.flush();

    let opts = RenderOptions {
        width,
        height,
        camera: Camera::new(eye, target),
        section_box,
        ssao: !no_ssao,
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
            writeln!(out, "{}", project.name(eid))
                .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
        }
    }
    Ok(0)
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
