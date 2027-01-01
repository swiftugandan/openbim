//! `bim catalog list <dir> --json` and `bim catalog use <dir> <catalog>:<sku>` (spec/catalogs.md).

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_doc::{Value, PROVENANCE_PROPS};

use crate::commands::emit;
use crate::json;
use crate::ops::{self, LineOp, LineValue};
use crate::project::{self, Project};
use crate::CliError;

type Outcome = Result<u8, CliError>;

pub(crate) fn catalog(args: &[OsString], out: &mut dyn Write) -> Outcome {
    let Some((sub, rest)) = args.split_first() else {
        return Err(CliError::Usage("`bim catalog` requires a subcommand (`list` or `use`)".to_string()));
    };
    match sub.to_str() {
        Some("list") => list(rest, out),
        Some("use") => use_product(rest, out),
        _ => Err(CliError::Usage(format!(
            "unknown catalog command `{}` (expected `list` or `use`)",
            sub.to_string_lossy()
        ))),
    }
}

fn list(args: &[OsString], out: &mut dyn Write) -> Outcome {
    let positional: Vec<&OsString> = args.iter().filter(|a| a.as_os_str() != "--json").collect();
    let [dir] = <[&OsString; 1]>::try_from(positional.as_slice()).map_err(|_| {
        CliError::Usage(format!("`bim catalog list <dir> --json` takes 1 operand, got {}", positional.len()))
    })?;
    let dir = Path::new(dir);
    project::check_dir(dir)?;
    let catalogs = bim_catalog::load_all(dir).map_err(|e| CliError::Input(e.to_string()))?;

    let mut text = String::from("{\"catalogs\":[");
    for (i, cat) in catalogs.iter().enumerate() {
        if i > 0 {
            text.push(',');
        }
        text.push_str("{\"catalog\":");
        json::write_str(&mut text, &cat.catalog);
        text.push_str(",\"version\":");
        json::write_str(&mut text, &cat.version);
        text.push_str(",\"manufacturer\":");
        json::write_str(&mut text, &cat.manufacturer);
        text.push_str(",\"products\":[");
        for (j, prod) in cat.products.iter().enumerate() {
            if j > 0 {
                text.push(',');
            }
            text.push_str("{\"sku\":");
            json::write_str(&mut text, &prod.sku);
            text.push_str(",\"category\":");
            json::write_str(&mut text, &prod.category);
            text.push_str(",\"name\":");
            json::write_str(&mut text, &prod.name);
            if let Some(t) = &prod.geometry_template {
                text.push_str(",\"geometry_template\":");
                json::write_str(&mut text, t);
            }
            text.push('}');
        }
        text.push_str("]}");
    }
    text.push_str("]}");
    emit(out, &text)?;
    Ok(0)
}

fn upsert_entity_ops(
    doc: &bim_doc::Document,
    seed: &str,
    kind: &str,
    desired: &std::collections::BTreeMap<String, Value>,
    ref_name: &dyn Fn(bim_doc::EntityId) -> String,
) -> Result<Vec<LineOp>, CliError> {
    let id = ops::resolve_id(seed);
    match doc.get(id) {
        None => {
            let mut out = Vec::with_capacity(1 + desired.len());
            out.push(LineOp::Create { seed: seed.to_string(), kind: kind.to_string() });
            for (key, value) in desired {
                out.push(LineOp::Set {
                    seed: seed.to_string(),
                    key: key.clone(),
                    value: LineValue::from_value(value, ref_name),
                });
            }
            Ok(out)
        }
        Some(existing) if existing.kind != kind => Err(CliError::Input(format!(
            "entity `{seed}` already exists as a {}",
            existing.kind
        ))),
        Some(existing) => {
            let has_removed = existing.props.keys().any(|k| {
                !PROVENANCE_PROPS.contains(&k.as_str())
                    && k != ops::NAME_PROP
                    && k != ops::SCHEMA_PROP
                    && !desired.contains_key(k)
            });
            let reserved_mismatch = existing.props.get(ops::NAME_PROP) != Some(&Value::Text(seed.to_string()))
                || existing.props.get(ops::SCHEMA_PROP) != Some(&Value::Num(f64::from(bim_doc::Document::SCHEMA_VERSION)));
            if has_removed || reserved_mismatch {
                // Document has no unset op; delete and recreate atomically in one transaction so
                // props removed from the catalogue disappear while Refs to `id` stay valid.
                let mut out = Vec::with_capacity(2 + desired.len());
                out.push(LineOp::Delete { seed: seed.to_string() });
                out.push(LineOp::Create { seed: seed.to_string(), kind: kind.to_string() });
                for (key, value) in desired {
                    out.push(LineOp::Set {
                        seed: seed.to_string(),
                        key: key.clone(),
                        value: LineValue::from_value(value, ref_name),
                    });
                }
                Ok(out)
            } else {
                let mut out = Vec::new();
                for (key, value) in desired {
                    if existing.props.get(key) != Some(value) {
                        out.push(LineOp::Set {
                            seed: seed.to_string(),
                            key: key.clone(),
                            value: LineValue::from_value(value, ref_name),
                        });
                    }
                }
                Ok(out)
            }
        }
    }
}

fn use_product(args: &[OsString], out: &mut dyn Write) -> Outcome {
    let [dir, pid_os] = <&[OsString; 2]>::try_from(args).map_err(|_| {
        CliError::Usage(format!("`bim catalog use <dir> <catalog>:<sku>` takes 2 operands, got {}", args.len()))
    })?;
    let dir = Path::new(dir);
    let pid = pid_os
        .to_str()
        .ok_or_else(|| CliError::Input(format!("product id `{}` is not valid UTF-8", pid_os.to_string_lossy())))?;
    let project = Project::open(dir)?;
    let catalogs = bim_catalog::load_all(dir).map_err(|e| CliError::Input(e.to_string()))?;
    let Some((cat, prod)) = bim_catalog::find(&catalogs, pid) else {
        return Err(CliError::Input(format!("unknown product `{pid}`")));
    };

    let mut desired = prod.entity_props(cat);
    let mut ops = Vec::new();
    let mat_seed = format!("{pid}:mat");
    let mat_id = ops::resolve_id(&mat_seed);
    let ref_name = |t: bim_doc::EntityId| if t == mat_id { mat_seed.clone() } else { t.to_string() };
    if let Some(mat_props) = prod.material_props() {
        ops.extend(upsert_entity_ops(&project.doc, &mat_seed, "Material", &mat_props, &ref_name)?);
        desired.insert("material".to_string(), Value::Ref(mat_id));
    }
    ops.extend(upsert_entity_ops(&project.doc, pid, "Product", &desired, &ref_name)?);

    if !ops.is_empty() {
        let mut scratch = project.doc.clone();
        for op in &ops {
            op.apply_to(&mut scratch).map_err(|e| CliError::Input(op.describe_error(&e)))?;
        }
        project.apply_ops(&ops, &scratch)?;
    }
    emit(out, pid)?;
    Ok(0)
}
