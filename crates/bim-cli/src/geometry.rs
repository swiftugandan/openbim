//! The compiled building geometry ([`bim_model`]) and the commands over it:
//!
//! * The `arch` trade's quantities (`bim solve --trade arch`) are computed by `bim_arch::ArchEngine`,
//!   registered by [`crate::engines`]; this module holds the shared option parser ([`parse`]).
//! * `bim export <dir> --format gltf --out <file>` writes the glTF 2.0 document of
//!   [`bim_model::gltf`]: one mesh node per element with `extras.id`.
//! * `bim export <dir> --format ifc --out <file>` writes the IFC4 file of [`bim_ifc::export`].
//! * `bim export <dir> --format ifcjson --out <file>` writes the ifcJSON 0.0.1 document of
//!   [`bim_ifc::ifcjson`]: the IFC4 export as an object list, with the exact document alongside,
//!   so `bim import` of it gives the document back (same content hash). A model with values ifcJSON
//!   cannot represent (a number that is not finite) exits 2.
//! * `bim export <dir> --format svg|dxf|pdf --view <view> --out <file>` writes the drawing of
//!   [`bim_draw`] (plan, section or elevation, spec/cli.md) as SVG, AutoCAD 2013 DXF or PDF 1.7;
//!   an unknown or unparseable view is a usage error (exit 2), as is `--view` with another format
//!   or a drawing format without it.
//!   Any other format is a usage error (exit 2). The file is written to a temporary file next to it and renamed into place.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::Path;

use bim_model::Model;

use crate::project::Project;
use crate::CliError;

type Outcome = Result<u8, CliError>;

/// Operands and `--flag value` / `--json` options, in any order.
pub(crate) struct Parsed<'a> {
    pub(crate) positional: Vec<&'a OsString>,
    values: Vec<(&'static str, &'a OsString)>,
    pub(crate) json: bool,
}

pub(crate) fn parse<'a>(args: &'a [OsString], valued: &[&'static str], form: &str) -> Result<Parsed<'a>, CliError> {
    parse_with_repeatable(args, valued, &[], form)
}

pub(crate) fn parse_with_repeatable<'a>(
    args: &'a [OsString],
    valued: &[&'static str],
    repeatable: &[&'static str],
    form: &str,
) -> Result<Parsed<'a>, CliError> {
    let usage = |what: String| CliError::Usage(format!("`bim {form}`: {what}"));
    let mut p = Parsed { positional: Vec::new(), values: Vec::new(), json: false };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg == "--json" {
            if p.json {
                return Err(usage("`--json` given twice".into()));
            }
            p.json = true;
        } else if let Some(flag) = valued.iter().find(|f| arg.to_str() == Some(f)) {
            let value = it.next().ok_or_else(|| usage(format!("`{flag}` needs a value")))?;
            if !repeatable.contains(flag) && p.values.iter().any(|(f, _)| f == flag) {
                return Err(usage(format!("`{flag}` given twice")));
            }
            p.values.push((flag, value));
        } else if arg.to_str().is_some_and(|s| s.starts_with("--")) {
            return Err(usage(format!("unknown option `{}`", arg.to_string_lossy())));
        } else {
            p.positional.push(arg);
        }
    }
    if p.positional.len() != 1 {
        return Err(usage(format!("takes one directory, got {} operand(s)", p.positional.len())));
    }
    Ok(p)
}

impl Parsed<'_> {
    pub(crate) fn value(&self, flag: &str) -> Option<&OsString> {
        self.values.iter().find(|(f, _)| *f == flag).map(|(_, v)| *v)
    }

    pub(crate) fn values(&self, flag: &str) -> Vec<&OsString> {
        self.values.iter().filter(|(f, _)| *f == flag).map(|(_, v)| *v).collect()
    }
}

/// `bim export <dir> --format gltf|ifc|ifcjson --out <file>` and
/// `bim export <dir> --format svg|dxf|pdf --view <view> [--depth <m>] [--hidden on|off] [--auto-dims on|off] [--discipline <list>] [--scale <n>] [--font <path.ttf>] --out <file>`.
pub(crate) fn export(args: &[OsString], _out: &mut dyn Write, err: &mut dyn Write) -> Outcome {
    let form = "export <dir> --format <format> [--view <view>] [--depth <m>] [--hidden on|off] [--auto-dims on|off] [--discipline <list>] [--phase <p>] [--option <o>] [--link-root <dir>] [--scale <n>] [--font <path.ttf>] --out <file>";
    let p = parse_with_repeatable(
        args,
        &["--format", "--out", "--view", "--depth", "--hidden", "--auto-dims", "--discipline", "--phase", "--option", "--link-root", "--scale", "--font"],
        &["--font"],
        form,
    )?;
    if p.json {
        return Err(CliError::Usage(format!("`bim {form}`: `--json` is not an option of export")));
    }
    let format = p.value("--format").ok_or_else(|| CliError::Usage(format!("`bim {form}`: `--format` is required")))?;
    let file = p.value("--out").ok_or_else(|| CliError::Usage(format!("`bim {form}`: `--out` is required")))?;
    let Some(format) = format.to_str().filter(|f| ["gltf", "glb", "ifc", "ifcjson", "gbxml", "svg", "dxf", "pdf"].contains(f)) else {
        return Err(CliError::Usage(format!("unknown export format `{}` (known: gltf, glb, ifc, ifcjson, gbxml, svg, dxf, pdf)", format.to_string_lossy())));
    };
    let drawing_format = matches!(format, "svg" | "dxf" | "pdf");
    let view = p.value("--view");
    if drawing_format && view.is_none() {
        return Err(CliError::Usage(format!("`bim {form}`: `--view` is required for a drawing format")));
    }
    if !drawing_format {
        for flag in ["--view", "--depth", "--hidden", "--auto-dims", "--discipline", "--phase", "--option", "--scale", "--font"] {
            if p.value(flag).is_some() {
                return Err(CliError::Usage(format!("`bim {form}`: `{flag}` applies to drawing formats only")));
            }
        }
    }
    let depth_opt = match p.value("--depth") {
        Some(v) => {
            let s = v.to_str().ok_or_else(|| CliError::Usage(format!("`--depth` is not valid UTF-8")))?;
            let d = s
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite() && *x > 0.0)
                .ok_or_else(|| CliError::Usage(format!("invalid `--depth {s}`: expected positive finite number")))?;
            Some(d)
        }
        None => None,
    };
    let hidden_opt = match p.value("--hidden") {
        Some(v) => match v.to_str() {
            Some("on") => Some(true),
            Some("off") => Some(false),
            _ => {
                return Err(CliError::Usage(format!(
                    "invalid `--hidden {}`: expected `on` or `off`",
                    v.to_string_lossy()
                )))
            }
        },
        None => None,
    };
    let auto_dims_opt = match p.value("--auto-dims") {
        Some(v) => match v.to_str() {
            Some("on") => Some(true),
            Some("off") => Some(false),
            _ => {
                return Err(CliError::Usage(format!(
                    "invalid `--auto-dims {}`: expected `on` or `off`",
                    v.to_string_lossy()
                )))
            }
        },
        None => None,
    };
    let discipline_opt = match p.value("--discipline") {
        Some(v) => {
            let s = v.to_str().ok_or_else(|| CliError::Usage("`--discipline` is not valid UTF-8".into()))?;
            let ds = bim_draw::parse_disciplines(s).map_err(|m| CliError::Usage(format!("invalid `--discipline`: {m}")))?;
            Some(ds)
        }
        None => None,
    };
    let scale_opt = match p.value("--scale") {
        Some(v) => {
            let s = v.to_str().ok_or_else(|| CliError::Usage("`--scale` is not valid UTF-8".into()))?;
            let sc = bim_draw::parse_scale_denom(s).map_err(|m| CliError::Usage(format!("invalid `--scale`: {m}")))?;
            Some(sc)
        }
        None => None,
    };
    let project = Project::open(Path::new(p.positional[0]))?;
    let bytes = if format == "ifc" {
        let name = Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let text = bim_ifc::export::export_ifc4_with_kinds_string(&project.doc, &project.kinds, &name);
        if text.is_empty() {
            return Err(CliError::Input(format!("{}: the model has values IFC cannot represent", Path::new(file).display())));
        }
        text.into_bytes()
    } else if format == "ifcjson" {
        bim_ifc::ifcjson::export_ifcjson_string(&project.doc)
            .map_err(|e| CliError::Input(format!("{}: {e}", Path::new(file).display())))?
            .into_bytes()
    } else if format == "gbxml" {
        let names = project.doc.entities().map(|e| (e.id, project.name(e.id))).collect();
        let ctx = bim_plugin::EngineContext::new(&project.doc)
            .with_names(names)
            .with_kinds(&project.kinds);
        let energy_model = bim_energy::build_energy_model(&ctx);
        let bld_name = Path::new(p.positional[0])
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Building");
        bim_energy::gbxml::to_gbxml(&energy_model, &project.doc, bld_name).into_bytes()
    } else if let Some(view) = view {
        let view = view.to_str().ok_or_else(|| CliError::Usage(format!("view `{}` is not valid UTF-8", view.to_string_lossy())))?;
        let mut view = bim_draw::View::parse(&project.doc, view).map_err(|e| CliError::Usage(e.to_string()))?;
        if let Some(d) = depth_opt {
            view.depth = Some(d);
        }
        if let Some(h) = hidden_opt {
            view.hidden = Some(h);
        }
        if let Some(ad) = auto_dims_opt {
            view.auto_dims = ad;
        }
        if let Some(ds) = discipline_opt {
            view.disciplines = Some(ds);
        }
        if let Some(sc) = scale_opt {
            view.scale_denom = Some(sc);
        }
        let mut font_buffers: Vec<Vec<u8>> = Vec::new();
        if format == "pdf" {
            for fp in p.values("--font") {
                let path = Path::new(fp);
                let bytes = fs::read(path)
                    .map_err(|e| CliError::Input(format!("{}: {e}", path.display())))?;
                bim_draw::pdf::validate_font(&bytes)
                    .map_err(|e| CliError::Input(format!("{}: {e}", path.display())))?;
                font_buffers.push(bytes);
            }
        }
        let (phase_id, option_id) = crate::links::resolve_phase_option(&project.doc, p.value("--phase"), p.value("--option"))?;
        let link_root = p.value("--link-root").map(Path::new);
        let mut model = Model::compile_with_kinds(&project.doc, &project.kinds);
        crate::links::mount_project_links(&project, &mut model, link_root)?;
        let model = model.filter_phase_option(phase_id, option_id);
        for d in &model.diagnostics {
            let _ = writeln!(err, "bim: {}", d.message);
        }
        let filtered_doc = if phase_id.is_some() || option_id.is_some() {
            Some(bim_model::phase::filter_document(&project.doc, phase_id, option_id))
        } else {
            None
        };
        let draw_doc = filtered_doc.as_ref().unwrap_or(&project.doc);
        let drawing = bim_draw::draw(draw_doc, &model, &view);
        match format {
            "dxf" => bim_draw::dxf::to_dxf(&drawing).into_bytes(),
            "pdf" => {
                let slices: Vec<&[u8]> = font_buffers.iter().map(Vec::as_slice).collect();
                bim_draw::pdf::to_pdf_with_fonts(&drawing, &slices)
            }
            _ => bim_draw::svg::to_svg(&drawing).into_bytes(),
        }
    } else {
        let mut model = Model::compile_with_kinds(&project.doc, &project.kinds);
        crate::links::mount_project_links(&project, &mut model, p.value("--link-root").map(Path::new))?;
        for d in &model.diagnostics {
            let _ = writeln!(err, "bim: {}", d.message);
        }
        let is_glb = format == "glb"
            || Path::new(file)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("glb"));
        if is_glb {
            bim_model::gltf::model_to_glb_with_doc(&project.doc, &model)
        } else {
            bim_model::gltf::model_to_gltf_with_doc(&project.doc, &model).into_bytes()
        }
    };
    write_atomically(Path::new(file), &bytes)?;
    Ok(0)
}

/// Writes `bytes` to a temporary file next to `path` and renames it over `path`.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let fail = |e: std::io::Error| CliError::Input(format!("{}: {e}", path.display()));
    let name = path.file_name().ok_or_else(|| CliError::Input(format!("{}: not a file path", path.display())))?;
    let mut tmp_name = OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(tmp_name);
    let result = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(fail(e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;
    use crate::testutil::TempDir;

    fn run(args: &[&str]) -> (u8, String, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::run(&args, &mut out, &mut err);
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn solve_and_export_a_small_model() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("p");
        let d = dir.to_str().unwrap();
        assert_eq!(run(&["init", d]).0, 0);
        let ops = tmp.path().join("m.ops.json");
        fs::write(&ops, r#"{"schema":4,"ops":[
          {"op":"create","id":"L1","kind":"Level","props":{"elevation":0}},
          {"op":"create","id":"MA","kind":"Material","props":{"name":"a"}},
          {"op":"create","id":"MB","kind":"Material","props":{"name":"b"}},
          {"op":"create","id":"T","kind":"WallType","props":{"layer_thickness":[0.1,0.1],"layer_material":[{"ref":"MA"},{"ref":"MB"}],"layer_role":["cladding","core"]}},
          {"op":"create","id":"W","kind":"Wall","props":{"level":{"ref":"L1"},"type":{"ref":"T"},"x1":0,"y1":0,"x2":4,"y2":0,"height":3}},
          {"op":"create","id":"S","kind":"Slab","props":{"level":{"ref":"L1"},"boundary":[0,0,4,0,4,4,0,4],"thickness":0.2}}
        ]}"#).unwrap();
        assert_eq!(run(&["apply", d, ops.to_str().unwrap()]).0, 0);
        let (code, out, _) = run(&["solve", d, "--trade", "arch", "--json"]);
        assert_eq!(code, 0);
        let doc = json::parse(&out).unwrap();
        assert!(out.contains("\"id\":\"W\",\"volume\":2.4"), "{out}");
        assert!(out.contains("{\"material\":\"a\",\"volume\":1.2"), "{out}");
        assert!(
            out.contains("\"curtain_walls\":[]")
                && out.contains("\"openings\":[]")
                && out.contains("\"boq\":[")
                && out.matches('\n').count() == 1,
            "{out}"
        );
        assert!(matches!(doc, json::Json::Object(_)));
        let gl = tmp.path().join("m.gltf");
        let (code, out, err) = run(&["export", d, "--format", "gltf", "--out", gl.to_str().unwrap()]);
        assert_eq!((code, out.as_str()), (0, ""), "{err}");
        let text = fs::read_to_string(&gl).unwrap();
        assert!(json::parse(&text).is_ok());
        assert!(text.contains("\"extras\":{\"id\":\"W\""));
        let ifc = tmp.path().join("m.ifc");
        let (code, out, err) = run(&["export", d, "--format", "ifc", "--out", ifc.to_str().unwrap()]);
        assert_eq!((code, out.as_str()), (0, ""), "{err}");
        let text = fs::read_to_string(&ifc).unwrap();
        assert!(text.starts_with("ISO-10303-21;") && text.contains("FILE_SCHEMA(('IFC4X3_ADD2'));"), "{text}");
        let wall = bim_ifc::export::entity_guid(bim_doc::EntityId::derive("W"));
        assert!(text.contains(&format!("IFCWALL('{wall}'")), "{text}");
        assert!(text.contains("IFCSLAB(") && text.contains("'Pset_WallCommon'"));
        let dxf = tmp.path().join("m.dxf");
        let (code, out, err) = run(&["export", d, "--format", "dxf", "--view", "plan:L1@1.2", "--out", dxf.to_str().unwrap()]);
        assert_eq!((code, out.as_str()), (0, ""), "{err}");
        let text = fs::read_to_string(&dxf).unwrap();
        assert!(text.contains("  1\nAC1027\n") && text.contains("  0\nHATCH\n") && text.contains("1001\nOPENBIM\n1000\nW\n"), "{text}");
        let pdf = tmp.path().join("m.pdf");
        let (code, out, err) = run(&["export", d, "--format", "pdf", "--view", "plan:L1@1.2", "--out", pdf.to_str().unwrap()]);
        assert_eq!((code, out.as_str()), (0, ""), "{err}");
        let bytes = fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.7\n") && bytes.ends_with(b"%%EOF\n"));
        assert!(String::from_utf8_lossy(&bytes).contains("/OC /CUT BDC"));
        for fmt in ["dxf", "pdf"] {
            let (code, _, err) = run(&["export", d, "--format", fmt, "--view", "plan:NOPE@1.2", "--out", pdf.to_str().unwrap()]);
            assert_eq!(code, 2, "{err}");
        }
        let ifcjson = tmp.path().join("m.json");
        let (code, out, err) = run(&["export", d, "--format", "ifcjson", "--out", ifcjson.to_str().unwrap()]);
        assert_eq!((code, out.as_str()), (0, ""), "{err}");
        let text = fs::read_to_string(&ifcjson).unwrap();
        assert!(json::parse(&text).is_ok(), "{text}");
        assert!(text.starts_with("{\n  \"type\": \"ifcJSON\",\n  \"version\": \"0.0.1\",\n  \"schemaIdentifier\": \"IFC4X3_ADD2\""), "{text}");
        // The wall's object has the GlobalId of the IFC export, in UUID form, and carries the entity.
        let uuid = bim_ifc::guid::to_uuid(bim_doc::EntityId::derive("W").0);
        assert!(text.contains(&format!("\"type\": \"IfcWall\",\n      \"globalId\": \"{uuid}\"")), "{text}");
        assert!(text.contains("\"openbimEntity\"") && text.contains("\"kind\": \"WallType\""));
        assert!(!text.contains(&bim_ifc::export::entity_guid(bim_doc::EntityId::derive("W"))));
    }

    #[test]
    fn usage_errors() {
        for args in [
            &["solve"][..],
            &["solve", "d"],
            &["solve", "d", "--trade"],
            &["solve", "d", "--trade", "nope", "--json"],
            &["solve", "d", "e", "--trade", "arch"],
            &["solve", "d", "--trade", "arch", "--bogus"],
            &["export", "d", "--format", "gltf"],
            &["export", "d", "--format", "ifcjson"],
            &["export", "d", "--out", "f"],
            &["export", "d", "--format", "obj", "--out", "f"],
            &["export", "d", "--format", "svg", "--out", "f"],
            &["export", "d", "--format", "dxf", "--out", "f"],
            &["export", "d", "--format", "pdf", "--out", "f"],
            &["export", "d", "--format", "ifc", "--view", "plan:L1@1.2", "--out", "f"],
            &["export", "d", "--format", "gltf", "--view", "elevation:s", "--out", "f"],
            &["export", "d", "--format", "ifcjson", "--view", "elevation:s", "--out", "f"],
            &["export", "d", "--format", "gbxml", "--view", "plan:L1@1.2", "--out", "f"],
            &["export", "d", "--format", "gbxml", "--depth", "5", "--out", "f"],
            &["export", "d", "--format", "ifc", "--font", "a.ttf", "--out", "f"],
            &["export", "d", "--format", "pdf", "--view", "plan:L1@1.2", "--font", "--out", "f"],
        ] {
            let (code, out, err) = run(args);
            assert_eq!(code, 2, "{args:?}");
            assert_eq!(out, "");
            assert!(err.contains("usage:"), "{args:?}: {err}");
        }
        let (code, _, _) = run(&["solve", "/nonexistent/bim-dir", "--trade", "arch", "--json"]);
        assert_eq!(code, 2);
    }

    #[test]
    fn detail_view_export_writes_clipped_svg_dxf_and_pdf() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("p");
        let d = dir.to_str().unwrap();
        assert_eq!(run(&["init", d]).0, 0);
        let ops = tmp.path().join("m.ops.json");
        fs::write(
            &ops,
            r#"{"schema":4,"ops":[
              {"op":"create","id":"L1","kind":"Level","props":{"elevation":0}},
              {"op":"create","id":"MA","kind":"Material","props":{"name":"concrete"}},
              {"op":"create","id":"T","kind":"WallType","props":{"layer_thickness":[0.2],"layer_material":[{"ref":"MA"}],"layer_role":["core"]}},
              {"op":"create","id":"W","kind":"Wall","props":{"level":{"ref":"L1"},"type":{"ref":"T"},"x1":0,"y1":0,"x2":4,"y2":0,"height":3}}
            ]}"#,
        )
        .unwrap();
        assert_eq!(run(&["apply", d, ops.to_str().unwrap()]).0, 0);
        for (fmt, marker) in [("svg", "id=\"detail-crop\""), ("dxf", "AC1027"), ("pdf", "%PDF-1.7")] {
            let out_f = tmp.path().join(format!("det.{fmt}"));
            let (code, _, err) = run(&[
                "export",
                d,
                "--format",
                fmt,
                "--view",
                "detail:plan:L1@1.2@0,-0.5,2,1;scale=20",
                "--out",
                out_f.to_str().unwrap(),
            ]);
            assert_eq!(code, 0, "{fmt}: {err}");
            let body = String::from_utf8_lossy(&fs::read(&out_f).unwrap()).into_owned();
            assert!(body.contains(marker), "{fmt}: missing {marker}");
        }
    }
}
