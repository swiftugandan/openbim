//! Compensating forward-op undo/redo history for `bim-wasm` (`spec/web.md`).
//!
//! Each mutating transaction records exact forward `Op` sequences transforming `after -> before`
//! (undo) and `before -> after` (redo) without ever truncating `Document::log()`.

use std::collections::{BTreeMap, BTreeSet};

use bim_doc::{Document, Entity, EntityId, Op, Value};

#[derive(Debug, Clone)]
pub(crate) struct HistoryEntry {
    pub undo_ops: Vec<Op>,
    pub redo_ops: Vec<Op>,
    pub names: Vec<(EntityId, String)>,
}

/// Exact value equality matching `bim-cli::sync::same_value` (distinguishes `-0.0` from `+0.0`).
pub(crate) fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => x.to_bits() == y.to_bits(),
        (Value::Text(x), Value::Text(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Ref(x), Value::Ref(y)) => x == y,
        (Value::List(xs), Value::List(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same_value(x, y))
        }
        _ => false,
    }
}

fn push_create(entity: &Entity, out: &mut Vec<Op>) {
    out.push(Op::Create {
        id: entity.id,
        kind: entity.kind.clone(),
    });
    for (key, value) in &entity.props {
        out.push(Op::Set {
            id: entity.id,
            key: key.clone(),
            value: value.clone(),
        });
    }
}

fn push_diff(before: Option<&Entity>, after: Option<&Entity>, out: &mut Vec<Op>) {
    match (before, after) {
        (None, None) => {}
        (Some(gone), None) => {
            out.push(Op::Delete { id: gone.id });
        }
        (None, Some(added)) => push_create(added, out),
        (Some(b), Some(a)) => {
            if b.kind != a.kind || b.props.keys().any(|k| !a.props.contains_key(k)) {
                out.push(Op::Delete { id: b.id });
                push_create(a, out);
                return;
            }
            for (key, value) in &a.props {
                if b.props.get(key).is_none_or(|old| !same_value(old, value)) {
                    out.push(Op::Set {
                        id: a.id,
                        key: key.clone(),
                        value: value.clone(),
                    });
                }
            }
        }
    }
}

/// Captures the pre-mutation state of all entities touched by `doc_ops`.
pub(crate) fn snapshot_touched(
    doc: &Document,
    doc_ops: &[Op],
) -> (BTreeSet<EntityId>, BTreeMap<EntityId, Option<Entity>>) {
    let mut touched = BTreeSet::new();
    for op in doc_ops {
        let id = match op {
            Op::Create { id, .. } | Op::Set { id, .. } | Op::Delete { id } => *id,
        };
        touched.insert(id);
    }
    let before = touched
        .iter()
        .map(|&id| (id, doc.get(id).cloned()))
        .collect();
    (touched, before)
}

/// Builds a compensating `(undo_ops, redo_ops)` history entry from pre-mutation snapshots and the
/// post-mutation document. Returns `None` when the net state did not change.
pub(crate) fn build_entry(
    touched: &BTreeSet<EntityId>,
    before: &BTreeMap<EntityId, Option<Entity>>,
    after: &Document,
    names: Vec<(EntityId, String)>,
) -> Option<HistoryEntry> {
    let mut undo_ops = Vec::new();
    let mut redo_ops = Vec::new();
    for &id in touched {
        let b = before.get(&id).and_then(Option::as_ref);
        let a = after.get(id);
        push_diff(a, b, &mut undo_ops);
        push_diff(b, a, &mut redo_ops);
    }
    if undo_ops.is_empty() && redo_ops.is_empty() {
        return None;
    }
    Some(HistoryEntry {
        undo_ops,
        redo_ops,
        names,
    })
}
