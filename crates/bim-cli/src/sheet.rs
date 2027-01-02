//! `bim sheet <dir> <sheet.json> --format svg|pdf|dxf --out <f>`: multi-viewport sheet composition
//! over [`bim_draw::sheet`].

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::Path;

use bim_draw::sheet::{compose_sheet, to_dxf, to_pdf, to_svg, SheetError, SheetSize, SheetSpec, ViewportScale, ViewportSpec};
use bim_model::Model;

use crate::geometry::write_atomically;
use crate::json::{self, Json};
use crate::project::Project;
use crate::CliError;

type Outcome = Result<u8, CliError>;

/// Runs `bim sheet <dir> <sheet.json> --format svg|pdf|dxf --out <file>`.
pub(crate) fn sheet(args: &[OsString], _out: &mut dyn Write, err: &mut dyn Write) -> Outcome {
    let form = "sheet <dir> <sheet.json> --format svg|pdf|dxf --out <file>";
    let usage = |what: String| CliError::Usage(format!("`bim {form}`: {what}"));

    let mut positional: Vec<&OsString> = Vec::new();
    let mut format: Option<&OsString> = None;
    let mut out_path: Option<&OsString> = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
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
            Some(s) if s.starts_with("--") => {
                return Err(usage(format!("unknown option `{s}`")));
            }
            _ => positional.push(arg),
        }
    }
    if positional.len() != 2 {
        return Err(usage(format!("takes <dir> and <sheet.json>, got {} operand(s)", positional.len())));
    }
    let format = format.ok_or_else(|| usage("`--format` is required".into()))?;
    let out_path = out_path.ok_or_else(|| usage("`--out` is required".into()))?;
    let Some(format) = format.to_str().filter(|f| matches!(*f, "svg" | "pdf" | "dxf")) else {
        return Err(usage(format!("unknown sheet format `{}` (known: svg, pdf, dxf)", format.to_string_lossy())));
    };

    let project = Project::open(Path::new(positional[0]))?;
    let spec_path = Path::new(positional[1]);
    let raw = fs::read_to_string(spec_path).map_err(|e| CliError::Input(format!("{}: {e}", spec_path.display())))?;
    let spec = parse_sheet_spec(&raw).map_err(|e| CliError::Input(format!("{}: {e}", spec_path.display())))?;

    let model = Model::compile_with_kinds(&project.doc, &project.kinds);
    let composed = match compose_sheet(&project.doc, &model, &spec) {
        Ok(s) => s,
        Err(SheetError::Overlap(msg)) => {
            let _ = writeln!(err, "bim: sheet overlap: {msg}");
            return Ok(1);
        }
        Err(SheetError::View(e)) => return Err(CliError::Usage(e.to_string())),
    };
    let bytes = match format {
        "dxf" => to_dxf(&composed).into_bytes(),
        "pdf" => to_pdf(&composed),
        _ => to_svg(&composed).into_bytes(),
    };
    write_atomically(Path::new(out_path), &bytes)?;
    Ok(0)
}

fn parse_sheet_spec(raw: &str) -> Result<SheetSpec, String> {
    let root = json::parse(raw)?;
    let Json::Object(entries) = root else {
        return Err(format!("expected a JSON object, got {}", root.type_name()));
    };
    let size_val = find_unique(&entries, "size")?.ok_or("missing `size`")?;
    let size = parse_size(size_val)?;

    let vps_val = find_unique(&entries, "viewports")?.ok_or("missing `viewports`")?;
    let Json::Array(vp_items) = vps_val else {
        return Err(format!("`viewports` must be an array, got {}", vps_val.type_name()));
    };
    let mut viewports = Vec::with_capacity(vp_items.len());
    for (i, item) in vp_items.iter().enumerate() {
        viewports.push(parse_viewport(item).map_err(|e| format!("viewports[{i}]: {e}"))?);
    }

    let title = match find_unique(&entries, "title")? {
        None => Vec::new(),
        Some(Json::Object(fields)) => {
            let mut out = Vec::with_capacity(fields.len());
            for (k, v) in fields {
                let Json::Str(s) = v else {
                    return Err(format!("title.{k} must be a string, got {}", v.type_name()));
                };
                out.push((k.clone(), s.clone()));
            }
            out
        }
        Some(other) => return Err(format!("`title` must be an object, got {}", other.type_name())),
    };

    Ok(SheetSpec { size, viewports, title })
}

fn find_unique<'a>(entries: &'a [(String, Json)], key: &str) -> Result<Option<&'a Json>, String> {
    let mut found = None;
    for (k, v) in entries {
        if k == key {
            if found.is_some() {
                return Err(format!("duplicate key `{key}`"));
            }
            found = Some(v);
        }
    }
    Ok(found)
}

fn parse_size(v: &Json) -> Result<SheetSize, String> {
    match v {
        Json::Str(name) => SheetSize::from_name(name).ok_or_else(|| format!("unknown sheet size `{name}` (known: A0, A1, A2, A3, A4, or [w, h])")),
        Json::Array(arr) if arr.len() == 2 => {
            let w = as_positive_num(&arr[0], "size[0]")?;
            let h = as_positive_num(&arr[1], "size[1]")?;
            Ok(SheetSize::Custom(w, h))
        }
        Json::Array(arr) => Err(format!("`size` array must have 2 elements, got {}", arr.len())),
        other => Err(format!("`size` must be a string or [w, h], got {}", other.type_name())),
    }
}

fn parse_viewport(v: &Json) -> Result<ViewportSpec, String> {
    let Json::Object(entries) = v else {
        return Err(format!("expected an object, got {}", v.type_name()));
    };
    let view = match find_unique(entries, "view")?.ok_or("missing `view`")? {
        Json::Str(s) => s.clone(),
        other => return Err(format!("`view` must be a string, got {}", other.type_name())),
    };
    let scale = match find_unique(entries, "scale")?.ok_or("missing `scale`")? {
        Json::Str(s) if s.eq_ignore_ascii_case("auto") => ViewportScale::Auto,
        Json::Str(s) => return Err(format!("unknown `scale` string `{s}` (expected positive number or \"auto\")")),
        other => ViewportScale::Fixed(as_positive_num(other, "scale")?),
    };
    let title = match find_unique(entries, "title")? {
        None => None,
        Some(Json::Str(s)) => Some(s.clone()),
        Some(other) => return Err(format!("`title` must be a string, got {}", other.type_name())),
    };
    let x = as_num(find_unique(entries, "x")?.ok_or("missing `x`")?, "x")?;
    let y = as_num(find_unique(entries, "y")?.ok_or("missing `y`")?, "y")?;
    let w = as_positive_num(find_unique(entries, "w")?.ok_or("missing `w`")?, "w")?;
    let h = as_positive_num(find_unique(entries, "h")?.ok_or("missing `h`")?, "h")?;
    Ok(ViewportSpec { view, scale, title, x, y, w, h })
}

fn as_num(v: &Json, field: &str) -> Result<f64, String> {
    match v {
        Json::Num(x) if x.is_finite() => Ok(*x),
        other => Err(format!("`{field}` must be a finite number, got {}", other.type_name())),
    }
}

fn as_positive_num(v: &Json, field: &str) -> Result<f64, String> {
    let x = as_num(v, field)?;
    if x > 0.0 {
        Ok(x)
    } else {
        Err(format!("`{field}` must be positive, got {x}"))
    }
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
        ] {
            let (code, out, err) = run(args);
            assert_eq!(code, 2, "{args:?}");
            assert_eq!(out, "");
            assert!(err.contains("usage:"), "{args:?}: {err}");
        }
        assert!(parse_sheet_spec(r#"{"size":"A3","viewports":[],"title":{"a":1}}"#).is_err());
        assert!(parse_sheet_spec(r#"{"size":[0,10],"viewports":[]}"#).is_err());
        assert!(parse_sheet_spec(r#"{"size":"B9","viewports":[]}"#).is_err());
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
            r#"{"schema":3,"ops":[
              {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
              {"op":"create","id":"MC","kind":"Material","props":{"name":"concrete"}},
              {"op":"create","id":"MI","kind":"Material","props":{"name":"insulation"}},
              {"op":"create","id":"WT1","kind":"WallType","props":{"layer_thickness":[0.2,0.1],"layer_material":[{"ref":"MC"},{"ref":"MI"}]}},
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
            assert!(content.contains("Demo") && content.contains("A-01"), "{fmt}: missing title");
        }
    }
}
