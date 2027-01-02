//! Canonical schema, conventions, and Datalog relation catalog shared by `bim schema` and
//! `bim-mcp` (`bim://doc/schema` and `bim://doc/schema/{kind}`).

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use bim_doc::Document;
use bim_query::BUILTIN_RELATIONS;
use bim_schema::{core_spec, CoreKindSpec, FieldType, KindRegistry, CONVENTIONS, CORE_SPECS};
use serde_json::{json, Map, Value};

use crate::project::Project;
use crate::CliError;

fn core_kind_json(spec: &CoreKindSpec) -> Value {
    let props: Vec<Value> = spec
        .props
        .iter()
        .map(|p| {
            let mut m = Map::new();
            m.insert("name".to_string(), json!(p.name));
            m.insert("required".to_string(), json!(p.required));
            m.insert("type".to_string(), json!(p.field.prop_type().name()));
            match p.field {
                FieldType::Num { min, max, min_exclusive, integer } => {
                    if let Some(v) = min {
                        m.insert("min".to_string(), json!(v));
                    }
                    if let Some(v) = max {
                        m.insert("max".to_string(), json!(v));
                    }
                    if min_exclusive {
                        m.insert("min_exclusive".to_string(), json!(true));
                    }
                    if integer {
                        m.insert("integer".to_string(), json!(true));
                    }
                }
                FieldType::NumEnum { allowed } => {
                    m.insert("enum".to_string(), json!(allowed));
                }
                FieldType::Text { allowed, non_empty } => {
                    if let Some(opts) = allowed {
                        m.insert("enum".to_string(), json!(opts));
                    }
                    if non_empty {
                        m.insert("non_empty".to_string(), json!(true));
                    }
                }
                FieldType::Ref { targets } | FieldType::ListRef { targets } => {
                    if !targets.is_empty() {
                        m.insert("targets".to_string(), json!(targets));
                    }
                }
                FieldType::ListNum { min_len, max_len, modulo, min, max, integer } => {
                    if let Some(v) = min_len {
                        m.insert("min_len".to_string(), json!(v));
                    }
                    if let Some(v) = max_len {
                        m.insert("max_len".to_string(), json!(v));
                    }
                    if let Some(v) = modulo {
                        m.insert("modulo".to_string(), json!(v));
                    }
                    if let Some(v) = min {
                        m.insert("min".to_string(), json!(v));
                    }
                    if let Some(v) = max {
                        m.insert("max".to_string(), json!(v));
                    }
                    if integer {
                        m.insert("integer".to_string(), json!(true));
                    }
                }
                FieldType::ListText { allowed } => {
                    if let Some(opts) = allowed {
                        m.insert("enum".to_string(), json!(opts));
                    }
                }
                FieldType::Color => {
                    m.insert("format".to_string(), json!("css_string_or_linear_rgb_list"));
                }
                FieldType::ShapeFaces => {
                    m.insert("format".to_string(), json!("list_of_faces_of_loops_of_vertex_indices"));
                }
                FieldType::Bool | FieldType::AnyList => {}
            }
            Value::Object(m)
        })
        .collect();
    json!({
        "name": spec.name,
        "physical": spec.physical,
        "closed": spec.closed,
        "kernel_only": spec.kernel_only,
        "props": props,
    })
}

fn extension_kinds_json(kinds: &KindRegistry) -> Vec<Value> {
    kinds
        .kinds()
        .into_iter()
        .filter_map(|name| {
            let def = kinds.kind(&name)?;
            let package = def.package.as_ref()?;
            let props: Vec<Value> = def
                .props
                .iter()
                .map(|(k, t)| json!({ "name": k, "type": t.name() }))
                .collect();
            Some(json!({
                "name": def.name,
                "package": package,
                "props": props,
            }))
        })
        .collect()
}

/// Returns the canonical conventions map from `bim_schema::CONVENTIONS`.
pub fn conventions_json() -> Value {
    let mut m = Map::new();
    for c in CONVENTIONS {
        m.insert(c.key.to_string(), json!(c.summary));
    }
    Value::Object(m)
}

/// Returns all 21 built-in Datalog relation signatures from `bim_query::BUILTIN_RELATIONS`.
pub fn relations_json() -> Value {
    Value::Array(BUILTIN_RELATIONS.iter().map(|r| json!(r.signature)).collect())
}

/// Full canonical schema catalog (`schema_version`, `conventions`, `datalog_relations`,
/// `core_kinds`, `extension_kinds`). Shared verbatim by `bim schema --json` and `bim://doc/schema`.
pub fn full_schema_json(kinds: &KindRegistry) -> Value {
    let core_kinds: Vec<Value> = CORE_SPECS.iter().map(core_kind_json).collect();
    json!({
        "schema_version": Document::SCHEMA_VERSION,
        "conventions": conventions_json(),
        "datalog_relations": relations_json(),
        "core_kinds": core_kinds,
        "extension_kinds": extension_kinds_json(kinds),
    })
}

/// Compact single-kind schema catalog for progressive disclosure (`bim schema --kind <K>` and
/// `bim://doc/schema/{kind}`), including only conventions relevant to that kind.
pub fn kind_schema_json(kinds: &KindRegistry, kind: &str) -> Option<Value> {
    let convention_keys: &[&str] = match kind {
        "WallType" | "Wall" => &["wall_type_layers"],
        "RoofPlane" | "Roof" => &["roof_plane_elevation"],
        "Beam" => &["beam_z_offset"],
        "AssemblyInstance" | "AssemblyDefinition" => &["assembly_instance_level"],
        "Shape" | "ComponentInstance" => &["shape_faces"],
        _ => &[],
    };
    let mut relevant = Map::new();
    for c in CONVENTIONS {
        if convention_keys.contains(&c.key) {
            relevant.insert(c.key.to_string(), json!(c.summary));
        }
    }

    if let Some(spec) = core_spec(kind) {
        let mut obj = core_kind_json(spec);
        if let Some(map) = obj.as_object_mut() {
            map.insert("schema_version".to_string(), json!(Document::SCHEMA_VERSION));
            if !relevant.is_empty() {
                map.insert("conventions".to_string(), Value::Object(relevant));
            }
        }
        return Some(obj);
    }

    let def = kinds.kind(kind)?;
    let package = def.package.as_ref()?;
    let props: Vec<Value> = def
        .props
        .iter()
        .map(|(k, t)| json!({ "name": k, "type": t.name() }))
        .collect();
    Some(json!({
        "schema_version": Document::SCHEMA_VERSION,
        "name": def.name,
        "package": package,
        "props": props,
    }))
}

/// `bim schema [<dir>] [--kind <K>] [--conventions] [--relations] [--json]`.
pub(crate) fn schema_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let usage = |what: &str| {
        CliError::Usage(format!(
            "`bim schema [<dir>] [--kind <K>] [--conventions] [--relations] [--json]`: {what}"
        ))
    };
    let mut dir: Option<std::path::PathBuf> = None;
    let mut kind: Option<String> = None;
    let mut show_conventions = false;
    let mut show_relations = false;
    let mut as_json = false;

    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--json" {
            as_json = true;
        } else if arg == "--conventions" {
            show_conventions = true;
        } else if arg == "--relations" {
            show_relations = true;
        } else if arg == "--kind" {
            let val = rest.next().ok_or_else(|| usage("`--kind` needs a kind name"))?;
            let val = val
                .to_str()
                .ok_or_else(|| usage("`--kind` must be valid UTF-8"))?;
            if kind.replace(val.to_string()).is_some() {
                return Err(usage("`--kind` given twice"));
            }
        } else if arg.to_str().is_some_and(|s| s.starts_with('-')) {
            return Err(usage(&format!("unknown option `{}`", arg.to_string_lossy())));
        } else if dir.replace(std::path::PathBuf::from(arg)).is_some() {
            return Err(usage("takes at most one directory"));
        }
    }

    let kinds = match dir.as_deref() {
        Some(p) => Project::open(Path::new(p))?.kinds,
        None => KindRegistry::core(),
    };

    if let Some(kind_name) = kind.as_deref() {
        let Some(payload) = kind_schema_json(&kinds, kind_name) else {
            let err = bim_schema::SchemaError::UnknownKind(kind_name.to_string());
            return Err(CliError::Input(err.display_with_hint(&kinds)));
        };
        if as_json {
            let text = serde_json::to_string(&payload).map_err(|e| CliError::Internal(e.to_string()))?;
            writeln!(out, "{text}").map_err(|e| CliError::Input(e.to_string()))?;
        } else {
            writeln!(out, "{} (schema {})", kind_name, Document::SCHEMA_VERSION)
                .map_err(|e| CliError::Input(e.to_string()))?;
            if let Some(props) = payload["props"].as_array() {
                for p in props {
                    let req = if p["required"].as_bool().unwrap_or(false) { "req" } else { "opt" };
                    let mut extra = Vec::new();
                    if let Some(opts) = p["enum"].as_array() {
                        let vals: Vec<String> = opts.iter().map(|v| v.to_string()).collect();
                        extra.push(format!("enum=[{}]", vals.join(",")));
                    }
                    if let Some(tgts) = p["targets"].as_array() {
                        let vals: Vec<&str> = tgts.iter().filter_map(Value::as_str).collect();
                        extra.push(format!("targets=[{}]", vals.join("|")));
                    }
                    let suffix = if extra.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", extra.join(" "))
                    };
                    writeln!(
                        out,
                        "  {} {}: {}{}",
                        req,
                        p["name"].as_str().unwrap_or(""),
                        p["type"].as_str().unwrap_or(""),
                        suffix
                    )
                    .map_err(|e| CliError::Input(e.to_string()))?;
                }
            }
            if let Some(conv) = payload["conventions"].as_object() {
                for (k, v) in conv {
                    writeln!(out, "convention {k}: {}", v.as_str().unwrap_or(""))
                        .map_err(|e| CliError::Input(e.to_string()))?;
                }
            }
        }
        return Ok(0);
    }

    if show_conventions && !show_relations {
        let payload = json!({ "schema_version": Document::SCHEMA_VERSION, "conventions": conventions_json() });
        if as_json {
            writeln!(out, "{}", serde_json::to_string(&payload).map_err(|e| CliError::Internal(e.to_string()))?)
                .map_err(|e| CliError::Input(e.to_string()))?;
        } else {
            for c in CONVENTIONS {
                writeln!(out, "{}: {}", c.key, c.summary).map_err(|e| CliError::Input(e.to_string()))?;
            }
        }
        return Ok(0);
    }

    if show_relations && !show_conventions {
        let payload = json!({
            "schema_version": Document::SCHEMA_VERSION,
            "datalog_relations": BUILTIN_RELATIONS
                .iter()
                .map(|r| json!({ "name": r.name, "arity": r.arity, "signature": r.signature, "description": r.description }))
                .collect::<Vec<_>>(),
        });
        if as_json {
            writeln!(out, "{}", serde_json::to_string(&payload).map_err(|e| CliError::Internal(e.to_string()))?)
                .map_err(|e| CliError::Input(e.to_string()))?;
        } else {
            for r in BUILTIN_RELATIONS {
                writeln!(out, "{} — {}", r.signature, r.description)
                    .map_err(|e| CliError::Input(e.to_string()))?;
            }
        }
        return Ok(0);
    }

    let payload = full_schema_json(&kinds);
    if as_json {
        writeln!(out, "{}", serde_json::to_string(&payload).map_err(|e| CliError::Internal(e.to_string()))?)
            .map_err(|e| CliError::Input(e.to_string()))?;
    } else {
        writeln!(out, "schema {} ({} core kinds, {} relations)", Document::SCHEMA_VERSION, CORE_SPECS.len(), BUILTIN_RELATIONS.len())
            .map_err(|e| CliError::Input(e.to_string()))?;
        for spec in CORE_SPECS {
            writeln!(out, "  {}", spec.name).map_err(|e| CliError::Input(e.to_string()))?;
        }
        for ext in extension_kinds_json(&kinds) {
            writeln!(out, "  {} (extension)", ext["name"].as_str().unwrap_or(""))
                .map_err(|e| CliError::Input(e.to_string()))?;
        }
    }
    Ok(0)
}
