//! `bim sheet <dir> <sheet.json> --format svg|pdf|dxf --out <f>`: multi-viewport sheet composition
//! over [`bim_draw::sheet`].

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::Path;

use bim_draw::pdf::validate_font;
use bim_draw::sheet::{
    compose_sheet_set, parse_sheet_set_spec, title_block_rect, to_dxf_set, to_pdf_set_with_fonts,
    to_svg_set, SheetError,
};
use bim_model::Model;

use crate::commands::emit;
use crate::geometry::write_atomically;
use crate::project::Project;
use crate::CliError;

type Outcome = Result<u8, CliError>;

/// Runs `bim sheet <dir> <sheet.json> (--dry-run [--json] | --format svg|pdf|dxf [--font <path.ttf>] --out <file>)`.
pub(crate) fn sheet(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> Outcome {
    let form = "sheet <dir> <sheet.json> (--dry-run [--json] | --format svg|pdf|dxf [--font <path.ttf>] --out <file>)";
    let usage = |what: String| CliError::Usage(format!("`bim {form}`: {what}"));

    let mut positional: Vec<&OsString> = Vec::new();
    let mut format: Option<&OsString> = None;
    let mut out_path: Option<&OsString> = None;
    let mut font_paths: Vec<&OsString> = Vec::new();
    let mut dry_run = false;
    let mut as_json = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--dry-run") => {
                if dry_run {
                    return Err(usage("`--dry-run` given twice".into()));
                }
                dry_run = true;
            }
            Some("--json") => {
                if as_json {
                    return Err(usage("`--json` given twice".into()));
                }
                as_json = true;
            }
            Some("--format") => {
                if format.is_some() {
                    return Err(usage("`--format` given twice".into()));
                }
                format = Some(it.next().ok_or_else(|| usage("`--format` needs a value".into()))?);
            }
            Some("--out") => {
                if out_path.is_some() {
                    return Err(usage("`--out` given twice".into()));
                }
                out_path = Some(it.next().ok_or_else(|| usage("`--out` needs a value".into()))?);
            }
            Some("--font") => {
                font_paths.push(it.next().ok_or_else(|| usage("`--font` needs a value".into()))?);
            }
            Some(s) if s.starts_with("--") => {
                return Err(usage(format!("unknown option `{s}`")));
            }
            _ => positional.push(arg),
        }
    }
    if positional.len() != 2 {
        return Err(usage(format!("takes <dir> and <sheet.json>, got {} operand(s)", positional.len())));
    }

    let project = Project::open(Path::new(positional[0]))?;
    let spec_path = Path::new(positional[1]);
    let raw = fs::read_to_string(spec_path).map_err(|e| CliError::Input(format!("{}: {e}", spec_path.display())))?;
    let spec = match parse_sheet_set_spec(&raw) {
        Ok(s) => s,
        Err(e) => {
            if dry_run && as_json {
                let payload = serde_json::json!({
                    "valid": false,
                    "paper_size": null,
                    "title_block_rect": null,
                    "viewports": [],
                    "errors": [format!("{}: {e}", spec_path.display())],
                });
                emit(out, &serde_json::to_string(&payload).map_err(|er| CliError::Internal(er.to_string()))?)?;
            }
            return Err(CliError::Input(format!("{}: {e}", spec_path.display())));
        }
    };

    if dry_run {
        let mut errors: Vec<String> = Vec::new();
        let mut viewports_out = Vec::new();
        let mut first_paper = serde_json::Value::Null;
        let mut first_tb = serde_json::Value::Null;
        for (si, sh) in spec.sheets.iter().enumerate() {
            let (w, h) = sh.size.dimensions_mm();
            let tb = title_block_rect(w, h, &sh.title);
            if si == 0 {
                first_paper = serde_json::json!({ "width_mm": w, "height_mm": h });
                first_tb = serde_json::json!(tb);
            }
            for (vi, vp) in sh.viewports.iter().enumerate() {
                if vp.x < 0.0 || vp.y < 0.0 || vp.x + vp.w > w + 1e-6 || vp.y + vp.h > h + 1e-6 {
                    errors.push(format!(
                        "sheet[{si}] viewport[{vi}] ({}) exceeds paper bounds ({w}x{h} mm)",
                        vp.view
                    ));
                }
                if let Some(t) = tb {
                    if vp.x < t[2] && vp.x + vp.w > t[0] && vp.y < t[3] && vp.y + vp.h > t[1] {
                        errors.push(format!(
                            "sheet[{si}] viewport[{vi}] ({}) overlaps title block",
                            vp.view
                        ));
                    }
                }
                viewports_out.push(serde_json::json!({
                    "sheet": si,
                    "view": vp.view,
                    "x": vp.x,
                    "y": vp.y,
                    "w": vp.w,
                    "h": vp.h,
                }));
            }
            for i in 0..sh.viewports.len() {
                for j in (i + 1)..sh.viewports.len() {
                    let (a, b) = (&sh.viewports[i], &sh.viewports[j]);
                    if a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y {
                        errors.push(format!(
                            "sheet[{si}] viewports {i} ({}) and {j} ({}) overlap",
                            a.view, b.view
                        ));
                    }
                }
            }
        }
        let model = Model::compile_with_kinds(&project.doc, &project.kinds);
        if let Err(e) = compose_sheet_set(&project.doc, &model, &spec) {
            errors.push(e.to_string());
        }
        let valid = errors.is_empty();
        if as_json {
            let payload = serde_json::json!({
                "valid": valid,
                "paper_size": first_paper,
                "title_block_rect": first_tb,
                "viewports": viewports_out,
                "errors": errors,
            });
            emit(out, &serde_json::to_string(&payload).map_err(|e| CliError::Internal(e.to_string()))?)?;
        } else if valid {
            emit(out, &format!("valid sheets={} viewports={}", spec.sheets.len(), viewports_out.len()))?;
        } else {
            for e in &errors {
                emit(out, &format!("error: {e}"))?;
            }
        }
        return if valid {
            Ok(0)
        } else {
            Err(CliError::Input(errors.join("; ")))
        };
    }

    let format = format.ok_or_else(|| usage("`--format` is required (or pass `--dry-run`)".into()))?;
    let out_path = out_path.ok_or_else(|| usage("`--out` is required (or pass `--dry-run`)".into()))?;
    let Some(format) = format.to_str().filter(|f| matches!(*f, "svg" | "pdf" | "dxf")) else {
        return Err(usage(format!("unknown sheet format `{}` (known: svg, pdf, dxf)", format.to_string_lossy())));
    };

    let mut font_buffers: Vec<Vec<u8>> = Vec::new();
    if format == "pdf" {
        let base_dir = spec_path.parent().unwrap_or_else(|| Path::new(""));
        for fp in &spec.fonts {
            let p = Path::new(fp);
            let resolved = if p.is_absolute() { p.to_path_buf() } else { base_dir.join(p) };
            let bytes = fs::read(&resolved)
                .map_err(|e| CliError::Input(format!("{}: {e}", resolved.display())))?;
            validate_font(&bytes)
                .map_err(|e| CliError::Input(format!("{}: {e}", resolved.display())))?;
            font_buffers.push(bytes);
        }
        for fp in &font_paths {
            let p = Path::new(fp);
            let bytes = fs::read(p)
                .map_err(|e| CliError::Input(format!("{}: {e}", p.display())))?;
            validate_font(&bytes)
                .map_err(|e| CliError::Input(format!("{}: {e}", p.display())))?;
            font_buffers.push(bytes);
        }
    }

    let model = Model::compile_with_kinds(&project.doc, &project.kinds);
    let composed = match compose_sheet_set(&project.doc, &model, &spec) {
        Ok(s) => s,
        Err(SheetError::Overlap(msg)) => {
            let _ = writeln!(err, "bim: sheet overlap: {msg}");
            return Ok(1);
        }
        Err(SheetError::View(e)) => return Err(CliError::Usage(e.to_string())),
    };
    let bytes = match format {
        "dxf" => to_dxf_set(&composed).into_bytes(),
        "pdf" => {
            let slices: Vec<&[u8]> = font_buffers.iter().map(Vec::as_slice).collect();
            to_pdf_set_with_fonts(&composed, &slices)
        }
        _ => to_svg_set(&composed).into_bytes(),
    };
    write_atomically(Path::new(out_path), &bytes)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn run(args: &[&str]) -> (u8, String, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::run(&args, &mut out, &mut err);
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn sheet_usage_and_input_errors() {
        for args in [
            &["sheet"][..],
            &["sheet", "d"],
            &["sheet", "d", "s.json"],
            &["sheet", "d", "s.json", "--format", "svg"],
            &["sheet", "d", "s.json", "--out", "o.svg"],
            &["sheet", "d", "s.json", "--format", "png", "--out", "o.png"],
            &["sheet", "d", "s.json", "--format", "svg", "--format", "pdf", "--out", "o.svg"],
            &["sheet", "d", "s.json", "--format", "svg", "--out", "o.svg", "--json"],
            &["sheet", "d", "s.json", "extra", "--format", "svg", "--out", "o.svg"],
            &["sheet", "d", "s.json", "--format", "pdf", "--out", "o.pdf", "--font"],
        ] {
            let (code, out, err) = run(args);
            assert_eq!(code, 2, "{args:?}");
            assert_eq!(out, "");
            assert!(err.contains("usage:"), "{args:?}: {err}");
        }
        assert!(parse_sheet_set_spec(r#"{"size":"A3","viewports":[],"title":{"a":1}}"#).is_err());
        assert!(parse_sheet_set_spec(r#"{"size":[0,10],"viewports":[]}"#).is_err());
        assert!(parse_sheet_set_spec(r#"{"size":"B9","viewports":[]}"#).is_err());
    }

    #[test]
    fn sheet_command_writes_svg_pdf_and_dxf() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("p");
        let d = dir.to_str().unwrap();
        assert_eq!(run(&["init", d]).0, 0);
        let ops = tmp.path().join("ops.json");
        fs::write(
            &ops,
            r#"{"schema":4,"ops":[
              {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
              {"op":"create","id":"MC","kind":"Material","props":{"name":"concrete"}},
              {"op":"create","id":"MI","kind":"Material","props":{"name":"insulation"}},
              {"op":"create","id":"WT1","kind":"WallType","props":{"layer_thickness":[0.2,0.1],"layer_material":[{"ref":"MC"},{"ref":"MI"}],"layer_role":["core","insulation"]}},
              {"op":"create","id":"W1","kind":"Wall","props":{"level":{"ref":"L0"},"x1":0,"y1":0,"x2":10,"y2":0,"height":3,"type":{"ref":"WT1"}}}
            ]}"#,
        )
        .unwrap();
        assert_eq!(run(&["apply", d, ops.to_str().unwrap()]).0, 0);
        let spec = tmp.path().join("sheet.json");
        fs::write(
            &spec,
            r#"{"size":"A3","viewports":[{"view":"plan:L0@1.2","scale":100,"x":15,"y":150,"w":180,"h":120}],"title":{"project":"Demo","number":"A-01"}}"#,
        )
        .unwrap();
        for (fmt, marker) in [("svg", "width=\"420mm\" height=\"297mm\""), ("pdf", "%PDF-1.7"), ("dxf", "CONC_PRECAST")] {
            let out_file = tmp.path().join(format!("out.{fmt}"));
            let (code, out, err) = run(&["sheet", d, spec.to_str().unwrap(), "--format", fmt, "--out", out_file.to_str().unwrap()]);
            assert_eq!((code, out.as_str()), (0, ""), "{fmt}: {err}");
            let content = String::from_utf8_lossy(&fs::read(&out_file).unwrap()).into_owned();
            assert!(content.contains(marker), "{fmt}: missing {marker}");
            if fmt == "pdf" {
                assert!(content.contains("/Subtype /CIDFontType2") && content.contains("/Outlines "), "pdf missing CID font or outlines");
            } else {
                assert!(content.contains("Demo") && content.contains("A-01"), "{fmt}: missing title");
            }
        }
    }

    #[test]
    fn sheet_set_bundle_writes_multi_sheet_svg_pdf_and_dxf() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("p");
        let d = dir.to_str().unwrap();
        assert_eq!(run(&["init", d]).0, 0);
        let ops = tmp.path().join("ops.json");
        fs::write(
            &ops,
            r#"{"schema":4,"ops":[
              {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
              {"op":"create","id":"MC","kind":"Material","props":{"name":"concrete"}},
              {"op":"create","id":"WT1","kind":"WallType","props":{"layer_thickness":[0.2],"layer_material":[{"ref":"MC"}],"layer_role":["core"]}},
              {"op":"create","id":"W1","kind":"Wall","props":{"level":{"ref":"L0"},"x1":0,"y1":0,"x2":8,"y2":0,"height":3,"type":{"ref":"WT1"}}}
            ]}"#,
        )
        .unwrap();
        assert_eq!(run(&["apply", d, ops.to_str().unwrap()]).0, 0);
        let spec = tmp.path().join("set.json");
        fs::write(
            &spec,
            r#"{"sheets":[
              {"size":"A3","viewports":[{"view":"plan:L0@1.2","scale":"auto","x":15,"y":120,"w":180,"h":140}],"title":{"project":"Bundle","number":"A101","scale":"AUTO"}},
              {"size":"A3","viewports":[{"view":"elevation:s,auto_dims=on","scale":"auto","x":15,"y":120,"w":180,"h":140}],"title":{"project":"Bundle","number":"A201","scale":"AUTO"}}
            ]}"#,
        )
        .unwrap();
        let svg = tmp.path().join("set.svg");
        assert_eq!(run(&["sheet", d, spec.to_str().unwrap(), "--format", "svg", "--out", svg.to_str().unwrap()]).0, 0);
        let svg_txt = fs::read_to_string(&svg).unwrap();
        assert!(svg_txt.contains("data-sheet-count=\"2\"") && svg_txt.contains("A101") && svg_txt.contains("A201"));

        let dxf = tmp.path().join("set.dxf");
        assert_eq!(run(&["sheet", d, spec.to_str().unwrap(), "--format", "dxf", "--out", dxf.to_str().unwrap()]).0, 0);
        let dxf_txt = fs::read_to_string(&dxf).unwrap();
        assert!(dxf_txt.contains("*Paper_Space0") && dxf_txt.contains("\nINSERT\n") && dxf_txt.contains("A201"));

        let pdf = tmp.path().join("set.pdf");
        assert_eq!(run(&["sheet", d, spec.to_str().unwrap(), "--format", "pdf", "--out", pdf.to_str().unwrap()]).0, 0);
        let pdf_txt = String::from_utf8_lossy(&fs::read(&pdf).unwrap()).into_owned();
        assert!(pdf_txt.starts_with("%PDF-1.7\n") && pdf_txt.contains("/Count 2") && pdf_txt.contains("/Outlines "));
    }
}
