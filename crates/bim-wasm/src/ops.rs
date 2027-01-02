//! Strict JSON ops parsing and schema validation matching `bim-cli`'s `bim apply` contract
//! (spec/cli.md, spec/schema.md).

use std::fmt;

use bim_doc::{DocError, Document, EntityId, Op, Value};
use bim_schema::KindRegistry;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// Reserved prop holding the name an entity was created with (spec/schema.md).
const NAME_PROP: &str = "_name";
/// Reserved prop holding the schema version an entity was created under (spec/schema.md).
const SCHEMA_PROP: &str = "_schema";

/// A JSON value that preserves object member order and rejects duplicate keys.
#[derive(Debug)]
enum JsonVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn type_name(&self) -> &'static str {
        match self {
            JsonVal::Null => "null",
            JsonVal::Bool(_) => "boolean",
            JsonVal::Num(_) => "number",
            JsonVal::Str(_) => "string",
            JsonVal::Array(_) => "array",
            JsonVal::Object(_) => "object",
        }
    }
}

impl<'de> Deserialize<'de> for JsonVal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct JsonVisitor;

        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = JsonVal;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any valid JSON value")
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(JsonVal::Bool(v))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(JsonVal::Num(v as f64))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(JsonVal::Num(v as f64))
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                if v.is_finite() {
                    Ok(JsonVal::Num(v))
                } else {
                    Err(E::custom("number is not finite"))
                }
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(JsonVal::Str(v.to_string()))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(JsonVal::Str(v))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(JsonVal::Null)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(JsonVal::Null)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(JsonVal::Array(items))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut members: Vec<(String, JsonVal)> = Vec::new();
                while let Some((key, val)) = map.next_entry::<String, JsonVal>()? {
                    if members.iter().any(|(k, _)| k == &key) {
                        return Err(de::Error::custom(format!("duplicate member `{key}` in object")));
                    }
                    members.push((key, val));
                }
                Ok(JsonVal::Object(members))
            }
        }

        deserializer.deserialize_any(JsonVisitor)
    }
}

/// Object member extractor ensuring every field is known and consumed at most once.
struct Fields<'a>(Vec<(&'a str, &'a JsonVal)>);

impl<'a> Fields<'a> {
    fn new(members: &'a [(String, JsonVal)]) -> Self {
        Fields(members.iter().map(|(k, v)| (k.as_str(), v)).collect())
    }

    fn take(&mut self, name: &str) -> Option<&'a JsonVal> {
        let idx = self.0.iter().position(|(k, _)| *k == name)?;
        Some(self.0.remove(idx).1)
    }

    fn string(&mut self, name: &str) -> Result<&'a str, String> {
        match self.take(name) {
            Some(JsonVal::Str(s)) => Ok(s.as_str()),
            Some(other) => Err(format!("`{name}` must be a string, found {}", other.type_name())),
            None => Err(format!("missing member `{name}`")),
        }
    }

    fn finish(self) -> Result<(), String> {
        match self.0.first() {
            Some((k, _)) => Err(format!("unknown member `{k}`")),
            None => Ok(()),
        }
    }
}

pub(crate) enum DeleteMode {
    Dangle,
    Cascade,
    Rebind { rebind_to: String },
}

/// A parsed JSON op keeping entity names as written.
pub(crate) enum ParsedOp {
    Create { seed: String, kind: String },
    Set { seed: String, key: String, value: ParsedValue },
    Delete { seed: String, mode: DeleteMode },
}

pub(crate) enum ParsedValue {
    Num(f64),
    Text(String),
    Bool(bool),
    Ref(String),
    List(Vec<ParsedValue>),
}

impl ParsedValue {
    fn from_json(v: &JsonVal) -> Result<Self, String> {
        Ok(match v {
            JsonVal::Num(x) if x.is_finite() => ParsedValue::Num(*x),
            JsonVal::Num(_) => return Err("number is not finite".to_string()),
            JsonVal::Str(s) => ParsedValue::Text(s.clone()),
            JsonVal::Bool(b) => ParsedValue::Bool(*b),
            JsonVal::Array(items) => {
                ParsedValue::List(items.iter().map(ParsedValue::from_json).collect::<Result<_, _>>()?)
            }
            JsonVal::Object(members) => match members.as_slice() {
                [(key, JsonVal::Str(target))] if key == "ref" => ParsedValue::Ref(target.clone()),
                _ => return Err("an object value must be exactly {\"ref\": \"<id>\"}".to_string()),
            },
            JsonVal::Null => return Err("null is not a value".to_string()),
        })
    }

    fn collect_names(&self, out: &mut Vec<(EntityId, String)>) {
        match self {
            ParsedValue::Ref(target) => out.push((EntityId::parse(target), target.clone())),
            ParsedValue::List(items) => {
                for item in items {
                    item.collect_names(out);
                }
            }
            ParsedValue::Num(_) | ParsedValue::Text(_) | ParsedValue::Bool(_) => {}
        }
    }

    fn to_doc_value(&self) -> Value {
        match self {
            ParsedValue::Num(x) => Value::Num(*x),
            ParsedValue::Text(s) => Value::Text(s.clone()),
            ParsedValue::Bool(b) => Value::Bool(*b),
            ParsedValue::Ref(target) => Value::Ref(EntityId::parse(target)),
            ParsedValue::List(items) => Value::List(items.iter().map(ParsedValue::to_doc_value).collect()),
        }
    }
}

impl ParsedOp {
    fn seed(&self) -> &str {
        match self {
            ParsedOp::Create { seed, .. } | ParsedOp::Set { seed, .. } | ParsedOp::Delete { seed, .. } => seed,
        }
    }

    fn collect_names(&self, out: &mut Vec<(EntityId, String)>) {
        let seed = self.seed();
        out.push((EntityId::parse(seed), seed.to_string()));
        if let ParsedOp::Set { value, .. } = self {
            value.collect_names(out);
        }
    }

    fn to_doc_ops(&self) -> Vec<Op> {
        match self {
            ParsedOp::Create { seed, kind } => {
                let id = EntityId::parse(seed);
                vec![
                    Op::Create { id, kind: kind.clone() },
                    Op::Set { id, key: NAME_PROP.to_string(), value: Value::Text(seed.clone()) },
                    Op::Set {
                        id,
                        key: SCHEMA_PROP.to_string(),
                        value: Value::Num(f64::from(Document::SCHEMA_VERSION)),
                    },
                ]
            }
            ParsedOp::Set { seed, key, value } => {
                vec![Op::Set { id: EntityId::parse(seed), key: key.clone(), value: value.to_doc_value() }]
            }
            ParsedOp::Delete { seed, .. } => vec![Op::Delete { id: EntityId::parse(seed) }],
        }
    }
}

/// Parses a JSON ops document `{"schema": 4, "ops": [...]}` (spec/cli.md).
pub(crate) fn parse_json_ops(text: &str) -> Result<Vec<(usize, ParsedOp)>, String> {
    let root: JsonVal = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    let JsonVal::Object(members) = &root else {
        return Err(format!("a JSON ops file must be an object, found {}", root.type_name()));
    };
    let mut fields = Fields::new(members);
    let schema = fields.take("schema").ok_or("missing member `schema`")?;
    match schema {
        JsonVal::Num(x) if *x == f64::from(Document::SCHEMA_VERSION) => {}
        JsonVal::Num(x) => {
            return Err(format!("unsupported schema version {x} (expected {})", Document::SCHEMA_VERSION));
        }
        other => return Err(format!("`schema` must be a number, found {}", other.type_name())),
    }
    let ops = fields.take("ops").ok_or("missing member `ops`")?;
    fields.finish()?;
    let JsonVal::Array(ops) = ops else {
        return Err(format!("`ops` must be an array, found {}", ops.type_name()));
    };
    let mut out = Vec::new();
    for (index, op) in ops.iter().enumerate() {
        parse_single_op(op, &mut out).map_err(|e| format!("ops[{index}]: {e}"))?;
        // Replace tag on newly appended entries with the exact ops[] index.
        for entry in out.iter_mut().rev() {
            if entry.0 == usize::MAX {
                entry.0 = index;
            } else {
                break;
            }
        }
    }
    Ok(out)
}

fn parse_single_op(v: &JsonVal, out: &mut Vec<(usize, ParsedOp)>) -> Result<(), String> {
    let JsonVal::Object(members) = v else {
        return Err(format!("an op must be an object, found {}", v.type_name()));
    };
    let mut fields = Fields::new(members);
    let op = fields.string("op")?;
    match op {
        "create" => {
            let seed = fields.string("id")?;
            let kind = fields.string("kind")?;
            if kind.is_empty() {
                return Err("`kind` must not be empty".to_string());
            }
            out.push((usize::MAX, ParsedOp::Create { seed: seed.to_string(), kind: kind.to_string() }));
            if let Some(props) = fields.take("props") {
                let JsonVal::Object(props) = props else {
                    return Err(format!("`props` must be an object, found {}", props.type_name()));
                };
                for (key, val) in props {
                    let value = ParsedValue::from_json(val).map_err(|e| format!("prop `{key}`: {e}"))?;
                    out.push((usize::MAX, ParsedOp::Set { seed: seed.to_string(), key: key.clone(), value }));
                }
            }
        }
        "set" => {
            let seed = fields.string("id")?;
            let key = fields.string("key")?;
            let val = fields.take("value").ok_or("missing member `value`")?;
            let value = ParsedValue::from_json(val).map_err(|e| format!("`value`: {e}"))?;
            out.push((usize::MAX, ParsedOp::Set { seed: seed.to_string(), key: key.to_string(), value }));
        }
        "delete" => {
            let seed = fields.string("id")?;
            let mode_val = fields.take("mode");
            let rebind_val = fields.take("rebind_to");
            let mode = match (mode_val, rebind_val) {
                (None, None) => DeleteMode::Dangle,
                (Some(JsonVal::Str(m)), None) if m == "dangle" => DeleteMode::Dangle,
                (Some(JsonVal::Str(m)), None) if m == "cascade" => DeleteMode::Cascade,
                (Some(JsonVal::Str(m)), Some(JsonVal::Str(target))) if m == "rebind" => {
                    if target == seed {
                        return Err("`rebind_to` must differ from `id`".to_string());
                    }
                    DeleteMode::Rebind { rebind_to: target.clone() }
                }
                (Some(JsonVal::Str(m)), None) if m == "rebind" => {
                    return Err("delete with mode `rebind` requires `rebind_to`".to_string());
                }
                (Some(JsonVal::Str(m)), Some(_)) if m == "rebind" => {
                    return Err("`rebind_to` must be a string".to_string());
                }
                (Some(JsonVal::Str(m)), Some(_)) => {
                    return Err(format!("`rebind_to` is only valid with mode `rebind`, not `{m}`"));
                }
                (None, Some(_)) => {
                    return Err("`rebind_to` requires `mode`: \"rebind\"".to_string());
                }
                (Some(JsonVal::Str(m)), None) => {
                    return Err(format!("unknown delete mode `{m}` (expected dangle, cascade or rebind)"));
                }
                (Some(other), _) => {
                    return Err(format!("`mode` must be a string, found {}", other.type_name()));
                }
            };
            out.push((usize::MAX, ParsedOp::Delete { seed: seed.to_string(), mode }));
        }
        other => return Err(format!("unknown op `{other}` (expected create, set or delete)")),
    }
    fields.finish()
}

/// Validates and dry-runs all ops against a clone of `base`, desugaring `delete` modes into
/// primitive ops. On success returns the flattened primitive document ops and the entity names
/// mentioned by the batch (in order). On error nothing in `base` is mutated.
pub(crate) fn validate_and_prepare(
    base: &Document,
    json: &str,
) -> Result<(Vec<Op>, Vec<(EntityId, String)>), String> {
    let parsed = parse_json_ops(json)?;
    let kinds = KindRegistry::core();
    let mut scratch = base.clone();
    let mut doc_ops = Vec::new();
    let mut names = Vec::new();
    let mut touched = std::collections::BTreeSet::new();

    for (index, op) in &parsed {
        match op {
            ParsedOp::Create { seed, kind } => {
                kinds.check_author_create(kind, &[]).map_err(|e| format!("ops[{index}]: {e}"))?;
                for dop in op.to_doc_ops() {
                    scratch.apply(dop.clone()).map_err(|e| match e {
                        DocError::NotFound(_) => format!("ops[{index}]: entity `{seed}` not found"),
                        DocError::AlreadyExists(_) => format!("ops[{index}]: entity `{seed}` already exists"),
                    })?;
                    doc_ops.push(dop);
                }
                touched.insert(EntityId::parse(seed));
                op.collect_names(&mut names);
            }
            ParsedOp::Set { seed, key, value } => {
                if key.starts_with('_') {
                    return Err(format!("ops[{index}]: key `{key}` is reserved"));
                }
                let id = EntityId::parse(seed);
                let Some(entity) = scratch.get(id) else {
                    return Err(format!("ops[{index}]: entity `{seed}` not found"));
                };
                if kinds.kind(&entity.kind).is_some() {
                    kinds
                        .check_author_set(&entity.kind, key, &value.to_doc_value())
                        .map_err(|e| format!("ops[{index}]: {e}"))?;
                } else if bim_schema::is_kernel_only(&entity.kind) {
                    return Err(format!("ops[{index}]: kind `{}` is kernel-materialized and cannot be authored", entity.kind));
                }
                for dop in op.to_doc_ops() {
                    scratch.apply(dop.clone()).map_err(|e| match e {
                        DocError::NotFound(_) => format!("ops[{index}]: entity `{seed}` not found"),
                        DocError::AlreadyExists(_) => format!("ops[{index}]: entity `{seed}` already exists"),
                    })?;
                    doc_ops.push(dop);
                }
                touched.insert(id);
                op.collect_names(&mut names);
            }
            ParsedOp::Delete { seed, mode: DeleteMode::Dangle } => {
                let id = EntityId::parse(seed);
                if let Some(ent) = scratch.get(id) {
                    if bim_schema::is_kernel_only(&ent.kind) {
                        return Err(format!("ops[{index}]: kind `{}` is kernel-materialized and cannot be authored", ent.kind));
                    }
                }
                let dop = Op::Delete { id };
                scratch.apply(dop.clone()).map_err(|_| format!("ops[{index}]: entity `{seed}` not found"))?;
                doc_ops.push(dop);
                touched.remove(&id);
                op.collect_names(&mut names);
            }
            ParsedOp::Delete { seed, mode: DeleteMode::Cascade } => {
                let root = EntityId::parse(seed);
                let Some(ent) = scratch.get(root) else {
                    return Err(format!("ops[{index}]: entity `{seed}` not found"));
                };
                if bim_schema::is_kernel_only(&ent.kind) {
                    return Err(format!("ops[{index}]: kind `{}` is kernel-materialized and cannot be authored", ent.kind));
                }
                for del_id in scratch.cascade_delete_ids(root) {
                    let dop = Op::Delete { id: del_id };
                    scratch.apply(dop.clone()).map_err(|_| format!("ops[{index}]: entity `{seed}` not found"))?;
                    doc_ops.push(dop);
                    touched.remove(&del_id);
                }
                op.collect_names(&mut names);
            }
            ParsedOp::Delete { seed, mode: DeleteMode::Rebind { rebind_to } } => {
                let del_id = EntityId::parse(seed);
                let target_id = EntityId::parse(rebind_to);
                if del_id == target_id {
                    return Err(format!("ops[{index}]: `rebind_to` must differ from `id`"));
                }
                let Some(ent) = scratch.get(del_id) else {
                    return Err(format!("ops[{index}]: entity `{seed}` not found"));
                };
                if bim_schema::is_kernel_only(&ent.kind) {
                    return Err(format!("ops[{index}]: kind `{}` is kernel-materialized and cannot be authored", ent.kind));
                }
                if scratch.get(target_id).is_none() {
                    return Err(format!("ops[{index}]: rebind target `{rebind_to}` not found"));
                }
                let mut rewrites = Vec::new();
                for e in scratch.entities() {
                    if e.id == del_id || bim_schema::is_kernel_only(&e.kind) {
                        continue;
                    }
                    for (key, val) in &e.props {
                        if key.starts_with('_') {
                            continue;
                        }
                        let (next_val, changed) = val.rewrite_refs(del_id, target_id);
                        if changed {
                            if kinds.kind(&e.kind).is_some() {
                                kinds
                                    .check_author_set(&e.kind, key, &next_val)
                                    .map_err(|err| format!("ops[{index}]: rebind on `{key}`: {err}"))?;
                            }
                            rewrites.push((e.id, key.clone(), next_val));
                        }
                    }
                }
                for (src_id, key, next_val) in rewrites {
                    let dop = Op::Set { id: src_id, key, value: next_val };
                    scratch.apply(dop.clone()).map_err(|e| format!("ops[{index}]: {e}"))?;
                    doc_ops.push(dop);
                    touched.insert(src_id);
                }
                let dop = Op::Delete { id: del_id };
                scratch.apply(dop.clone()).map_err(|_| format!("ops[{index}]: entity `{seed}` not found"))?;
                doc_ops.push(dop);
                touched.remove(&del_id);
                names.push((target_id, rebind_to.clone()));
                op.collect_names(&mut names);
            }
        }
    }

    for id in touched {
        if let Some(entity) = scratch.get(id) {
            kinds.check_entity(&scratch, entity).map_err(|e| e.to_string())?;
        }
    }

    Ok((doc_ops, names))
}
