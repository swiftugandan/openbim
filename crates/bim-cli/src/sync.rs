//! The journal side of `bim sync` (crate `bim-sync` does the replicating).
//!
//! **Two representations of one document.** The journal `doc.oplog` is the source of truth for
//! the document and stays a plain text file. The sync log in `bim.sqlite` is the same history as
//! stamped edits (`bim_sync::OpLog`). A journal line becomes stamped edits one to one, except a
//! `create`, which is three: the create and the two reserved `set`s (`_name`, `_schema`) it implies
//! on replay. Edits arriving from other peers are written back into the journal as ordinary lines,
//! so `bim hash`, `show`, `validate` and every other command see merged state without knowing sync
//! exists.
//!
//! **Stamping is lazy.** `bim apply` is unchanged; local lines get their Lamport stamps when
//! `bim sync` runs, from the journal's tail since the last sync (the journal *marks*, below). A
//! stamp depends only on the persisted log and that tail, and is assigned before anything received
//! is merged, so a retried sync stamps the same lines identically (the server may already hold
//! them; identical edits merge as no-ops).
//!
//! **The journal is never rewritten.** After a merge the journal becomes the old bytes plus lines
//! that turn the document the journal replays to into the merged document ([`diff_ops`]). So
//! `bim-store` reconciles on its cheap prefix path, and a sync that has nothing to do touches no
//! file at all.
//!
//! **Crash safety.** A sync commits in this order, and a kill at any point leaves a state the next
//! sync repairs:
//!
//! 1. one SQLite transaction stores the new edits and the marks `journal_prev` (the journal as it
//!    is now) and `journal_cur` (the journal as it is about to become). Killed before the commit:
//!    nothing changed.
//! 2. a second transaction takes the write lock (so a concurrent `bim apply` waits), checks the
//!    journal is still the one that was read, and renames the new journal into place. Killed
//!    before the rename: the journal still matches `journal_prev`, so its tail is empty and the next
//!    sync derives the same new journal again.
//! 3. `bim-store` is brought in step (best effort; every write reconciles it anyway).
//!
//! On the next run the tail of the journal is what follows the longest mark it extends: after
//! `journal_cur` (the normal case), after `journal_prev` (killed in step 2, or an apply raced in),
//! and when the journal extends neither (somebody rewrote it) the tail is the difference between
//! the document the sync log stands for and the journal's document, which is the honest reading of
//! "the user changed the document".

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use bim_doc::{Document, Entity, EntityId, Value};
use bim_store::{bytes_hash, store_path, validate_branch_name, Store, DEFAULT_BRANCH, STORE_FILE};
use bim_sync::server::Backend;
use bim_sync::{
    same_state, same_value, BranchInfo, Checkpoint, ClientConfig, Materialized, OpLog, ServerConfig,
    StampedOp, SyncDb, SyncError, SyncOp, SyncValue,
};

use crate::json;
use crate::ops::{parse_text, LineOp, LineValue, NAME_PROP, SCHEMA_PROP};
use crate::project::{io_error, replace_journal, Project, OPLOG};
use crate::store::store_error;
use crate::CliError;

/// Meta key: the journal as the last sync left it.
pub(crate) const CUR: &str = "journal_cur";
/// Meta key: the journal as it was before the last sync wrote it.
pub(crate) const PREV: &str = "journal_prev";

/// A journal as remembered between syncs: its length and the hash of its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    len: u64,
    hash: u64,
}

impl Mark {
    pub(crate) fn of(bytes: &[u8]) -> Mark {
        Mark { len: bytes.len() as u64, hash: bytes_hash(bytes) }
    }

    pub(crate) fn encode(self) -> String {
        format!("{}:{:016x}", self.len, self.hash)
    }

    pub(crate) fn decode(text: &str) -> Option<Mark> {
        let (len, hash) = text.split_once(':')?;
        Some(Mark { len: len.parse().ok()?, hash: u64::from_str_radix(hash, 16).ok().filter(|_| hash.len() == 16)? })
    }
}

/// Returns the active branch name stored in `<dir>/bim.sqlite`, defaulting to `"main"`.
pub(crate) fn active_branch_name(dir: &Path) -> Result<String, CliError> {
    match Store::open_existing(dir).map_err(|e| store_error(dir, e))? {
        None => Ok(DEFAULT_BRANCH.to_string()),
        Some(store) => store.active_branch().map_err(|e| store_error(dir, e)),
    }
}

/// A sync failure as a command error: always an input error (exit 2), because the network and the
/// store fail like any file or peer the user pointed `bim` at.
pub(crate) fn sync_error(dir: &Path, error: SyncError) -> CliError {
    match error {
        SyncError::Sqlite(_) | SyncError::Corrupt(_) => CliError::Input(format!("{}: {error}", dir.join(STORE_FILE).display())),
        other => CliError::Input(format!("sync failed: {other}")),
    }
}

// ---- journal lines <-> stamped edits --------------------------------------------------------------

/// The edits a journal line stands for: a `create` is the create and the reserved sets it implies
/// on replay (`LineOp::to_ops`), anything else is one edit.
fn line_to_sync(op: &LineOp) -> Vec<SyncOp> {
    match op {
        LineOp::Create { seed, kind } => vec![
            SyncOp::Create { name: seed.clone(), kind: kind.clone() },
            SyncOp::Set { name: seed.clone(), key: NAME_PROP.to_string(), value: SyncValue::Text(seed.clone()) },
            SyncOp::Set {
                name: seed.clone(),
                key: SCHEMA_PROP.to_string(),
                value: SyncValue::Num(f64::from(Document::SCHEMA_VERSION)),
            },
        ],
        LineOp::Set { seed, key, value } => {
            vec![SyncOp::Set { name: seed.clone(), key: key.clone(), value: sync_value(value) }]
        }
        LineOp::Delete { seed } => vec![SyncOp::Delete { name: seed.clone() }],
    }
}

fn sync_value(value: &LineValue) -> SyncValue {
    match value {
        LineValue::Num(x) => SyncValue::Num(*x),
        LineValue::Text(s) => SyncValue::Text(s.clone()),
        LineValue::Ref(s) => SyncValue::Ref(s.clone()),
        LineValue::Bool(b) => SyncValue::Bool(*b),
        LineValue::List(items) => SyncValue::List(items.iter().map(sync_value).collect()),
    }
}

/// A document value as a journal value, naming Ref targets with `name`.
fn line_value(value: &Value, name: &dyn Fn(EntityId) -> String) -> LineValue {
    match value {
        Value::Num(x) => LineValue::Num(*x),
        Value::Text(s) => LineValue::Text(s.clone()),
        Value::Ref(id) => LineValue::Ref(name(*id)),
        Value::Bool(b) => LineValue::Bool(*b),
        Value::List(items) => LineValue::List(items.iter().map(|item| line_value(item, name)).collect()),
    }
}

/// Journal lines that turn `from` into `to` (entity by entity, ascending ids, so the same two
/// documents always give the same lines):
///
/// * an entity only `from` has: `delete`;
/// * an entity only `to` has, or one whose kind differs, or one that lost a prop (a journal cannot
///   unset): `delete` if it exists, then a `create` and a `set` for every prop the create does not
///   already give (`_name` is the seed, `_schema` is 4);
/// * otherwise a `set` for every prop that is new or differs (numbers by bit pattern, so `-0.0`
///   and `0.0` are different).
///
/// `name` gives the name to write for an id; it must parse back to that id.
/// Journal lines that turn `from` into `to` for a specific subset of entity ids (used by
/// compensating forward-op `bim undo` / `bim redo`).
pub(crate) fn diff_ops_for_ids(
    from: &Document,
    to: &Document,
    ids: &BTreeSet<EntityId>,
    name: &dyn Fn(EntityId) -> String,
) -> Vec<LineOp> {
    let mut out = Vec::new();
    for &id in ids {
        match (from.get(id), to.get(id)) {
            (None, None) => {}
            (Some(gone), None) => out.push(LineOp::Delete { seed: name(gone.id) }),
            (None, Some(added)) => create_ops(added, name, &mut out),
            (Some(before), Some(after)) => update_ops(before, after, name, &mut out),
        }
    }
    out
}

pub(crate) fn diff_ops(from: &Document, to: &Document, name: &dyn Fn(EntityId) -> String) -> Vec<LineOp> {
    let mut out = Vec::new();
    let (mut old, mut new) = (from.entities().peekable(), to.entities().peekable());
    loop {
        match (old.peek(), new.peek()) {
            (None, None) => break,
            (Some(gone), None) => {
                out.push(LineOp::Delete { seed: name(gone.id) });
                old.next();
            }
            (None, Some(added)) => {
                create_ops(added, name, &mut out);
                new.next();
            }
            (Some(before), Some(after)) => match before.id.cmp(&after.id) {
                std::cmp::Ordering::Less => {
                    out.push(LineOp::Delete { seed: name(before.id) });
                    old.next();
                }
                std::cmp::Ordering::Greater => {
                    create_ops(after, name, &mut out);
                    new.next();
                }
                std::cmp::Ordering::Equal => {
                    update_ops(before, after, name, &mut out);
                    old.next();
                    new.next();
                }
            },
        }
    }
    out
}

fn create_ops(entity: &Entity, name: &dyn Fn(EntityId) -> String, out: &mut Vec<LineOp>) {
    let seed = match entity.props.get(NAME_PROP) {
        Some(Value::Text(text)) if EntityId::parse(text) == entity.id => text.clone(),
        _ => name(entity.id),
    };
    out.push(LineOp::Create { seed: seed.clone(), kind: entity.kind.clone() });
    for (key, value) in &entity.props {
        let implied = match key.as_str() {
            NAME_PROP => Some(Value::Text(seed.clone())),
            SCHEMA_PROP => Some(Value::Num(f64::from(Document::SCHEMA_VERSION))),
            _ => None,
        };
        if implied.is_none_or(|implied| !same_value(&implied, value)) {
            out.push(LineOp::Set { seed: seed.clone(), key: key.clone(), value: line_value(value, name) });
        }
    }
}

fn update_ops(before: &Entity, after: &Entity, name: &dyn Fn(EntityId) -> String, out: &mut Vec<LineOp>) {
    if before.kind != after.kind || before.props.keys().any(|key| !after.props.contains_key(key)) {
        out.push(LineOp::Delete { seed: name(before.id) });
        create_ops(after, name, out);
        return;
    }
    for (key, value) in &after.props {
        if before.props.get(key).is_none_or(|old| !same_value(old, value)) {
            out.push(LineOp::Set { seed: name(after.id), key: key.clone(), value: line_value(value, name) });
        }
    }
}

/// How an id is written: the smallest name any edit gave it, else the name the journal gave it,
/// else its ULID text (which parses back to it).
pub(crate) fn name_of<'a>(merged: &'a Materialized, project: &'a Project) -> impl Fn(EntityId) -> String + 'a {
    move |id| {
        merged
            .names
            .get(&id)
            .cloned()
            .or_else(|| project.written_name(id).map(str::to_string))
            .unwrap_or_else(|| id.to_ulid_string())
    }
}

// ---- reading the project ---------------------------------------------------------------------------

/// The lines that turn the document `log` stands for into the journal's document.
fn state_diff(log: &OpLog, project: &Project) -> Vec<LineOp> {
    let view = log.materialize();
    let name = name_of(&view, project);
    diff_ops(&view.doc, &project.doc, &name)
}

/// If the journal is the marked journal or the marked journal plus whole new lines, how many ops
/// the marked part holds (so `project.ops[n..]` are the new ones).
fn marked_ops(project: &Project, mark: Mark) -> Option<usize> {
    let bytes = project.journal.as_bytes();
    let len = usize::try_from(mark.len).ok().filter(|&len| len <= bytes.len())?;
    if bytes_hash(&bytes[..len]) != mark.hash {
        return None;
    }
    if len == bytes.len() {
        return Some(project.ops.len());
    }
    // A cut inside a line proves nothing: the line may have been edited.
    if len != 0 && bytes[len - 1] != b'\n' {
        return None;
    }
    parse_text(project.journal.get(..len)?).ok().map(|marked| marked.len())
}

/// A project opened for syncing: what the journal and the sync log hold, and the journal's new
/// lines stamped. Nothing has been written.
pub(crate) struct Local {
    pub(crate) project: Project,
    pub(crate) active_branch: String,
    pub(crate) peer: u32,
    /// The project (or active branch) has no peer id yet: `peer` is a fresh one, stored by `persist`.
    peer_is_new: bool,
    /// The persisted edits plus `local`.
    pub(crate) log: OpLog,
    /// The journal's tail since the last sync, stamped.
    local: Vec<StampedOp>,
    /// The journal as the last sync left it.
    cur: Option<Mark>,
}

impl Local {
    /// Reads `dir`. Writes nothing, creates nothing, not even a missing `bim.sqlite`.
    pub(crate) fn load(dir: &Path) -> Result<Local, CliError> {
        let project = Project::open(dir)?;
        let active_branch = active_branch_name(dir)?;
        let fail = |e: SyncError| sync_error(dir, e);
        let (peer, mut log, cur, prev) = match SyncDb::open_existing(&store_path(dir)).map_err(fail)? {
            None => (None, OpLog::new(), None, None),
            Some(db) => {
                let mark = |key: &str| -> Result<Option<Mark>, CliError> {
                    Ok(db.meta(key).map_err(fail)?.as_deref().and_then(Mark::decode))
                };
                let branch_peer = db.branch_peer(&active_branch).map_err(fail)?;
                (branch_peer, db.load_log().map_err(fail)?, mark(CUR)?, mark(PREV)?)
            }
        };
        let (peer, peer_is_new) = match peer {
            Some(peer) => (peer, false),
            None => (bim_sync::random_peer(), true),
        };
        let marked = [cur, prev].into_iter().flatten().find_map(|mark| marked_ops(&project, mark).filter(|&n| n <= project.ops.len()));
        let tail: Vec<LineOp> = match marked {
            Some(marked) => project.ops[marked..].to_vec(),
            // Never synced: the whole journal is local.
            None if cur.is_none() && prev.is_none() && log.is_empty() => project.ops.clone(),
            // The journal is not one this log knows (rewritten by hand): the difference is the edit.
            None => state_diff(&log, &project),
        };
        let local = log.stamp_local(peer, tail.iter().flat_map(line_to_sync).collect()).map_err(fail)?;
        log.insert_all(local.clone()).map_err(fail)?;
        Ok(Local { project, active_branch, peer, peer_is_new, log, local, cur })
    }

    /// Merges `incoming` and makes the result durable, in the order the module docs describe.
    /// Returns the merged log. Nothing is written when there is nothing to do.
    ///
    /// Everything that can fail on bad input fails before the first write: a conflicting or
    /// invalid edit, a merged state the journal cannot express, a journal that is read-only.
    pub(crate) fn persist(mut self, incoming: Vec<StampedOp>) -> Result<OpLog, CliError> {
        let dir = self.project.dir.clone();
        let fail = |e: SyncError| sync_error(&dir, e);
        let fresh = self.log.insert_new(incoming).map_err(fail)?;
        let merged = self.log.materialize();
        let lines = diff_ops(&self.project.doc, &merged.doc, &name_of(&merged, &self.project));
        let new_journal = (!lines.is_empty()).then(|| self.project.appended(&lines));
        if let Some(text) = &new_journal {
            // The journal that will be on disk must replay to exactly the merged document.
            let replayed = Project::from_journal(&dir, text.clone()).map_err(|e| {
                CliError::Input(format!("the merged document cannot be written to the journal ({e}); nothing was changed"))
            })?;
            if !same_state(&replayed.doc, &merged.doc) {
                return Err(CliError::Input(
                    "the merged document cannot be written to the journal (an entity lacks `_name` or `_schema`?); nothing was changed"
                        .to_string(),
                ));
            }
            self.project.ensure_journal_writable()?;
        }
        let current = Mark::of(self.project.journal.as_bytes());
        let next = new_journal.as_deref().map_or(current, |text| Mark::of(text.as_bytes()));
        if self.local.is_empty() && fresh.is_empty() && new_journal.is_none() && !self.peer_is_new && self.cur == Some(current) {
            return Ok(self.log); // converged: not a byte is written
        }

        // The store and the sync tables exist from here on.
        Store::open_or_create(&dir).map_err(|e| store_error(&dir, e))?;
        let mut db = SyncDb::open_or_create(&store_path(&dir)).map_err(fail)?;
        let journal_path = dir.join(OPLOG);
        let read_journal = || fs::read(&journal_path).map_err(|e| io_error(&journal_path, &e));
        let changed = || CliError::Input(format!("{}: changed while this command was running; run it again", journal_path.display()));

        // Step 1: the edits and the marks, in one transaction.
        {
            let txn = db.transaction().map_err(fail)?;
            if read_journal()? != self.project.journal.as_bytes() {
                return Err(changed());
            }
            txn.insert_ops(&self.local).map_err(fail)?;
            txn.insert_ops(&fresh).map_err(fail)?;
            if self.peer_is_new && txn.set_branch_peer(&self.active_branch, self.peer).map_err(fail)? != self.peer {
                return Err(CliError::Input("another process gave this project its peer id meanwhile; run it again".to_string()));
            }
            txn.set_meta(PREV, &current.encode()).map_err(fail)?;
            txn.set_meta(CUR, &next.encode()).map_err(fail)?;
            txn.commit().map_err(fail)?;
        }

        // Step 2: the journal, under the write lock so a concurrent `bim apply` cannot interleave.
        if let Some(text) = new_journal {
            let txn = db.transaction().map_err(fail)?;
            if read_journal()? != self.project.journal.as_bytes() {
                // An apply got in between. The edits are stored; its lines follow `journal_prev`, so
                // the next sync merges both. This run did not converge, and says so.
                return Err(changed());
            }
            replace_journal(&dir, text.as_bytes()).map_err(|e| io_error(&journal_path, &e))?;
            txn.commit().map_err(fail)?;
            drop(db);
            // Step 3: bim-store, with no sync transaction open (two write locks would deadlock).
            if let Err(e) = Project::open(&dir).and_then(|project| project.sync_store()) {
                let _ = writeln!(std::io::stderr(), "bim: warning: {e}; the store catches up at the next write");
            }
        }
        Ok(self.log)
    }

    /// Persists an already-unioned branch merge `OpLog` (`ours ∪ theirs`), appending minimal
    /// forward journal lines and replacing `sync_ops` without re-stamping merged lines.
    pub(crate) fn persist_merged(self, merged_log: OpLog) -> Result<OpLog, CliError> {
        let dir = self.project.dir.clone();
        let fail = |e: SyncError| sync_error(&dir, e);
        let merged = merged_log.materialize();
        let lines = diff_ops(&self.project.doc, &merged.doc, &name_of(&merged, &self.project));
        let new_journal = (!lines.is_empty()).then(|| self.project.appended(&lines));
        if let Some(text) = &new_journal {
            let replayed = Project::from_journal(&dir, text.clone()).map_err(|e| {
                CliError::Input(format!("the merged document cannot be written to the journal ({e}); nothing was changed"))
            })?;
            if !same_state(&replayed.doc, &merged.doc) {
                return Err(CliError::Input(
                    "the merged document cannot be written to the journal; nothing was changed".to_string(),
                ));
            }
            self.project.ensure_journal_writable()?;
        }
        let current = Mark::of(self.project.journal.as_bytes());
        let next_text = new_journal.as_deref().unwrap_or(&self.project.journal);
        let next_mark = Mark::of(next_text.as_bytes());
        let next_bytes = next_text.as_bytes().to_vec();
        let next_ops_len = (self.project.ops.len() + lines.len()) as u64;
        let next_hash = format!("{:016x}", merged.doc.content_hash());

        Store::open_or_create(&dir).map_err(|e| store_error(&dir, e))?;
        let mut db = SyncDb::open_or_create(&store_path(&dir)).map_err(fail)?;
        let journal_path = dir.join(OPLOG);
        let read_journal = || fs::read(&journal_path).map_err(|e| io_error(&journal_path, &e));
        let changed = || CliError::Input(format!("{}: changed while this command was running; run it again", journal_path.display()));

        {
            let txn = db.transaction().map_err(fail)?;
            if read_journal()? != self.project.journal.as_bytes() {
                return Err(changed());
            }
            txn.replace_ops(&merged_log.to_vec()).map_err(fail)?;
            if self.peer_is_new && txn.set_branch_peer(&self.active_branch, self.peer).map_err(fail)? != self.peer {
                return Err(CliError::Input("another process gave this project its peer id meanwhile; run it again".to_string()));
            }
            txn.set_meta(PREV, &current.encode()).map_err(fail)?;
            txn.set_meta(CUR, &next_mark.encode()).map_err(fail)?;
            txn.commit().map_err(fail)?;
        }

        if let Some(text) = new_journal {
            let txn = db.transaction().map_err(fail)?;
            if read_journal()? != self.project.journal.as_bytes() {
                return Err(changed());
            }
            replace_journal(&dir, text.as_bytes()).map_err(|e| io_error(&journal_path, &e))?;
            txn.commit().map_err(fail)?;
        }
        drop(db);

        // Keep bim-store state and active branch ref in step.
        Project::open(&dir)?.sync_store()?;
        if let Some(mut store) = Store::open_existing(&dir).map_err(|e| store_error(&dir, e))? {
            if store.branch(&self.active_branch).map_err(|e| store_error(&dir, e))?.is_some() {
                let txn = store.transaction().map_err(|e| store_error(&dir, e))?;
                txn.update_branch_state(&self.active_branch, &next_hash, next_ops_len, &next_bytes)
                    .map_err(|e| store_error(&dir, e))?;
                txn.commit().map_err(|e| store_error(&dir, e))?;
            }
        }
        Ok(merged_log)
    }

    /// Resets `sync_ops` to a verified server checkpoint at `VV_c`, rebasing strictly-post-`VV_c`
    /// local ops and `post_ops` from the server so compacted tombstones cannot be resurrected.
    pub(crate) fn persist_reset(self, checkpoint: Checkpoint, post_ops: Vec<StampedOp>) -> Result<OpLog, CliError> {
        let dir = self.project.dir.clone();
        let fail = |e: SyncError| sync_error(&dir, e);
        let rebased = OpLog::from_checkpoint(
            &checkpoint,
            self.log.ops_after(&checkpoint.vv).into_iter().chain(post_ops),
        )
        .map_err(fail)?;
        let merged = rebased.materialize();
        let lines = diff_ops(&self.project.doc, &merged.doc, &name_of(&merged, &self.project));
        let new_journal = (!lines.is_empty()).then(|| self.project.appended(&lines));
        if let Some(text) = &new_journal {
            let replayed = Project::from_journal(&dir, text.clone()).map_err(|e| {
                CliError::Input(format!("the reset document cannot be written to the journal ({e}); nothing was changed"))
            })?;
            if !same_state(&replayed.doc, &merged.doc) {
                return Err(CliError::Input(
                    "the reset document cannot be written to the journal; nothing was changed".to_string(),
                ));
            }
            self.project.ensure_journal_writable()?;
        }
        let current = Mark::of(self.project.journal.as_bytes());
        let next = new_journal.as_deref().map_or(current, |text| Mark::of(text.as_bytes()));

        Store::open_or_create(&dir).map_err(|e| store_error(&dir, e))?;
        let mut db = SyncDb::open_or_create(&store_path(&dir)).map_err(fail)?;
        let journal_path = dir.join(OPLOG);
        let read_journal = || fs::read(&journal_path).map_err(|e| io_error(&journal_path, &e));
        let changed = || CliError::Input(format!("{}: changed while this command was running; run it again", journal_path.display()));

        {
            let txn = db.transaction().map_err(fail)?;
            if read_journal()? != self.project.journal.as_bytes() {
                return Err(changed());
            }
            txn.replace_ops_and_checkpoint(&rebased.to_vec(), &checkpoint).map_err(fail)?;
            if self.peer_is_new && txn.set_peer(self.peer).map_err(fail)? != self.peer {
                return Err(CliError::Input("another process gave this project its peer id meanwhile; run it again".to_string()));
            }
            txn.set_meta(PREV, &current.encode()).map_err(fail)?;
            txn.set_meta(CUR, &next.encode()).map_err(fail)?;
            txn.commit().map_err(fail)?;
        }

        if let Some(text) = new_journal {
            let txn = db.transaction().map_err(fail)?;
            if read_journal()? != self.project.journal.as_bytes() {
                return Err(changed());
            }
            replace_journal(&dir, text.as_bytes()).map_err(|e| io_error(&journal_path, &e))?;
            txn.commit().map_err(fail)?;
            drop(db);
            if let Err(e) = Project::open(&dir).and_then(|project| project.sync_store()) {
                let _ = writeln!(std::io::stderr(), "bim: warning: {e}; the store catches up at the next write");
            }
        }
        Ok(rebased)
    }
}

/// If `<dir>` already tracks a non-empty `sync_ops` log, assigns fresh Lamport stamps to any
/// newly appended journal ops (e.g., compensating undo/redo ops) without truncating `sync_ops`.
pub(crate) fn stamp_pending_local(dir: &Path) -> Result<(), CliError> {
    let fail = |e: SyncError| sync_error(dir, e);
    let Some(db) = SyncDb::open_existing(&store_path(dir)).map_err(fail)? else {
        return Ok(());
    };
    let has_log = db.meta(CUR).map_err(fail)?.is_some() || !db.load_log().map_err(fail)?.is_empty();
    drop(db);
    if has_log {
        let local = Local::load(dir)?;
        local.persist(Vec::new())?;
    }
    Ok(())
}

// ---- commands --------------------------------------------------------------------------------------

/// `bim sync <dir> <ws-url> [--token <tok>] [--branch <name>] [--tls-ca <pem>]`.
pub(crate) fn client(dir: &Path, url: &str, config: &ClientConfig) -> Result<u8, CliError> {
    validate_branch_name(&config.branch).map_err(|e| store_error(dir, e))?;
    let active = active_branch_name(dir)?;
    if config.branch == active {
        let local = Local::load(dir)?;
        let outcome = bim_sync::client::exchange_with_config(url, local.peer, &local.log, config)
            .map_err(|e| sync_error(dir, e))?;
        if let Some(checkpoint) = outcome.checkpoint_reset {
            local.persist_reset(checkpoint, outcome.ops)?;
        } else {
            local.persist(outcome.ops)?;
        }
        refresh_active_branch_ref(dir, &active)?;
        return Ok(0);
    }

    // Syncing an inactive branch updates only its isolated branch storage without mutating the
    // currently checked-out working tree (`doc.oplog`, `state_*`, or active `sync_ops`).
    Project::open(dir)?;
    let fail = |e: SyncError| sync_error(dir, e);
    let mut db = SyncDb::open_or_create(&store_path(dir)).map_err(fail)?;
    let peer = db.ensure_branch_peer(&config.branch).map_err(fail)?;
    let mut log = db.load_branch_log(&config.branch).map_err(fail)?;
    let outcome = bim_sync::client::exchange_with_config(url, peer, &log, config).map_err(fail)?;
    let checkpoint_reset = outcome.checkpoint_reset;
    let final_log = if let Some(ref ckpt) = checkpoint_reset {
        OpLog::from_checkpoint(ckpt, log.ops_after(&ckpt.vv).into_iter().chain(outcome.ops)).map_err(fail)?
    } else {
        log.insert_new(outcome.ops).map_err(fail)?;
        log
    };
    let materialized = final_log.materialize();
    let project = Project::open(dir)?;
    let lines = diff_ops(&Document::new(), &materialized.doc, &name_of(&materialized, &project));
    let mut journal_text = String::new();
    for line in &lines {
        journal_text.push_str(&line.to_string());
        journal_text.push('\n');
    }
    let head_rev = format!("{:016x}", materialized.doc.content_hash());
    let oplog_len = lines.len() as u64;

    {
        let txn = db.transaction().map_err(fail)?;
        txn.replace_branch_ops_and_checkpoint(&config.branch, &final_log.to_vec(), checkpoint_reset.as_ref())
            .map_err(fail)?;
        let mark = Mark::of(journal_text.as_bytes()).encode();
        txn.set_branch_meta(&config.branch, CUR, &mark).map_err(fail)?;
        txn.set_branch_meta(&config.branch, PREV, &mark).map_err(fail)?;
        txn.commit().map_err(fail)?;
    }
    drop(db);

    let mut store = Store::open_or_create(dir).map_err(|e| store_error(dir, e))?;
    let txn = store.transaction().map_err(|e| store_error(dir, e))?;
    let active_head = format!("{:016x}", project.doc.content_hash());
    if txn.branch(&active).map_err(|e| store_error(dir, e))?.is_none() {
        txn.upsert_branch(&active, &active_head, &active_head, project.ops.len() as u64)
            .map_err(|e| store_error(dir, e))?;
        txn.save_branch_journal(&active, project.journal.as_bytes(), project.ops.len() as u64)
            .map_err(|e| store_error(dir, e))?;
    }
    txn.upsert_branch(&config.branch, &head_rev, &head_rev, oplog_len)
        .map_err(|e| store_error(dir, e))?;
    txn.save_branch_journal(&config.branch, journal_text.as_bytes(), oplog_len)
        .map_err(|e| store_error(dir, e))?;
    txn.commit().map_err(|e| store_error(dir, e))?;
    Ok(0)
}

fn refresh_active_branch_ref(dir: &Path, active: &str) -> Result<(), CliError> {
    let Some(mut store) = Store::open_existing(dir).map_err(|e| store_error(dir, e))? else {
        return Ok(());
    };
    if store.branch(active).map_err(|e| store_error(dir, e))?.is_none() {
        return Ok(());
    }
    let project = Project::open(dir)?;
    let head = format!("{:016x}", project.doc.content_hash());
    let txn = store.transaction().map_err(|e| store_error(dir, e))?;
    txn.update_branch_state(active, &head, project.ops.len() as u64, project.journal.as_bytes())
        .map_err(|e| store_error(dir, e))?;
    txn.commit().map_err(|e| store_error(dir, e))
}

/// `bim compact <dir> [--json]`: writes a signed checkpoint snapshot recording `VV_c`, compacts
/// superseded LWW ops and old tombstones in `sync_ops` and `doc.oplog`, vacuums `bim.sqlite`, and
/// preserves the exact live `content_hash`.
pub(crate) fn compact(dir: &Path, as_json: bool, out: &mut dyn Write) -> Result<u8, CliError> {
    let local = Local::load(dir)?;
    let fail = |e: SyncError| sync_error(dir, e);
    let before_hash = local.project.doc.content_hash();
    let oplog_bytes_before = local.project.journal.len();
    let compacted = local.log.compact();
    let materialized = compacted.log.materialize();
    if materialized.doc.content_hash() != before_hash {
        return Err(CliError::Internal("compaction changed live content_hash".to_string()));
    }
    let lines = diff_ops(&Document::new(), &materialized.doc, &name_of(&materialized, &local.project));
    let mut compacted_text = String::new();
    for line in &lines {
        compacted_text.push_str(&line.to_string());
        compacted_text.push('\n');
    }
    let replayed = Project::from_journal(dir, compacted_text.clone())?;
    if replayed.doc.content_hash() != before_hash {
        return Err(CliError::Internal("compacted journal changed live content_hash".to_string()));
    }
    local.project.ensure_journal_writable()?;

    Store::open_or_create(dir).map_err(|e| store_error(dir, e))?;
    let mut db = SyncDb::open_or_create(&store_path(dir)).map_err(fail)?;
    let signing_key = db.ensure_checkpoint_key().map_err(fail)?;
    let ckpt = Checkpoint::sign(compacted.horizon.clone(), compacted.log.to_vec(), &signing_key).map_err(fail)?;
    let journal_path = dir.join(OPLOG);
    let new_mark = Mark::of(compacted_text.as_bytes());
    {
        let txn = db.transaction().map_err(fail)?;
        if fs::read(&journal_path).map_err(|e| io_error(&journal_path, &e))? != local.project.journal.as_bytes() {
            return Err(CliError::Input(format!(
                "{}: changed while this command was running; run it again",
                journal_path.display()
            )));
        }
        txn.replace_ops_and_checkpoint(&compacted.log.to_vec(), &ckpt).map_err(fail)?;
        if local.peer_is_new && txn.set_peer(local.peer).map_err(fail)? != local.peer {
            return Err(CliError::Input("another process gave this project its peer id meanwhile; run it again".to_string()));
        }
        txn.set_meta(PREV, &new_mark.encode()).map_err(fail)?;
        txn.set_meta(CUR, &new_mark.encode()).map_err(fail)?;
        replace_journal(dir, compacted_text.as_bytes()).map_err(|e| io_error(&journal_path, &e))?;
        if let Err(e) = txn.commit() {
            let _ = replace_journal(dir, local.project.journal.as_bytes());
            return Err(fail(e));
        }
    }
    db.vacuum().map_err(fail)?;
    drop(db);
    Project::open(dir)?.sync_store()?;

    let oplog_bytes_after = compacted_text.len();
    let hash_hex = format!("{before_hash:016x}");
    if as_json {
        let mut text = String::from("{\"content_hash\":");
        json::write_str(&mut text, &hash_hex);
        text.push_str(",\"horizon\":{");
        for (i, (&peer, &counter)) in compacted.horizon.iter().enumerate() {
            if i > 0 {
                text.push(',');
            }
            json::write_str(&mut text, &peer.to_string());
            text.push(':');
            text.push_str(&counter.to_string());
        }
        text.push_str("},\"sha256\":");
        json::write_str(&mut text, &ckpt.sha256_hex());
        text.push_str(",\"public_key\":");
        json::write_str(&mut text, &ckpt.public_key_hex());
        text.push_str(",\"signature\":");
        json::write_str(&mut text, &ckpt.signature_hex());
        text.push_str(&format!(
            ",\"ops_before\":{},\"ops_after\":{},\"tombstones_removed\":{},\"oplog_bytes_before\":{},\"oplog_bytes_after\":{}}}",
            compacted.ops_before, compacted.ops_after, compacted.tombstones_removed, oplog_bytes_before, oplog_bytes_after
        ));
        writeln!(out, "{text}").map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
    } else {
        writeln!(
            out,
            "compacted {hash_hex}: {} -> {} ops, {} -> {} bytes, {} tombstones removed",
            compacted.ops_before, compacted.ops_after, oplog_bytes_before, oplog_bytes_after, compacted.tombstones_removed
        )
        .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
    }
    Ok(0)
}

/// The project directory behind a server. All state is read from the directory at every call, so
/// a restarted server, or edits made to the directory by other commands, lose nothing.
struct DirBackend {
    dir: PathBuf,
}

impl Backend for DirBackend {
    fn snapshot(&mut self) -> Result<OpLog, String> {
        Local::load(&self.dir).and_then(|local| local.persist(Vec::new())).map_err(|e| e.to_string())
    }

    fn merge(&mut self, ops: Vec<StampedOp>) -> Result<OpLog, String> {
        Local::load(&self.dir).and_then(|local| local.persist(ops)).map_err(|e| e.to_string())
    }

    fn checkpoint(&mut self) -> Result<Option<Checkpoint>, String> {
        match SyncDb::open_existing(&store_path(&self.dir)).map_err(|e| e.to_string())? {
            None => Ok(None),
            Some(db) => db.load_checkpoint().map_err(|e| e.to_string()),
        }
    }

    fn snapshot_branch(&mut self, branch: &str) -> Result<OpLog, String> {
        validate_branch_name(branch).map_err(|e| e.to_string())?;
        let active = active_branch_name(&self.dir).map_err(|e| e.to_string())?;
        if branch == active {
            return self.snapshot();
        }
        match SyncDb::open_existing(&store_path(&self.dir)).map_err(|e| e.to_string())? {
            None => Ok(OpLog::new()),
            Some(db) => db.load_branch_log(branch).map_err(|e| e.to_string()),
        }
    }

    fn merge_branch(&mut self, branch: &str, ops: Vec<StampedOp>) -> Result<OpLog, String> {
        validate_branch_name(branch).map_err(|e| e.to_string())?;
        let active = active_branch_name(&self.dir).map_err(|e| e.to_string())?;
        if branch == active {
            let merged = self.merge(ops)?;
            let _ = refresh_active_branch_ref(&self.dir, &active);
            return Ok(merged);
        }
        Store::open_or_create(&self.dir).map_err(|e| e.to_string())?;
        let mut db = SyncDb::open_or_create(&store_path(&self.dir)).map_err(|e| e.to_string())?;
        let mut log = db.load_branch_log(branch).map_err(|e| e.to_string())?;
        let fresh = log.insert_new(ops).map_err(|e| e.to_string())?;
        if !fresh.is_empty() {
            let txn = db.transaction().map_err(|e| e.to_string())?;
            txn.insert_branch_ops(branch, &fresh).map_err(|e| e.to_string())?;
            txn.commit().map_err(|e| e.to_string())?;
        }
        drop(db);
        let materialized = log.materialize();
        let head_rev = format!("{:016x}", materialized.doc.content_hash());
        let op_count = log.len() as u64;
        if let Ok(mut store) = Store::open_or_create(&self.dir) {
            if let Ok(txn) = store.transaction() {
                let _ = txn.upsert_branch(branch, &head_rev, &head_rev, op_count);
                let _ = txn.commit();
            }
        }
        Ok(log)
    }

    fn checkpoint_branch(&mut self, branch: &str) -> Result<Option<Checkpoint>, String> {
        validate_branch_name(branch).map_err(|e| e.to_string())?;
        let active = active_branch_name(&self.dir).map_err(|e| e.to_string())?;
        if branch == active {
            return self.checkpoint();
        }
        match SyncDb::open_existing(&store_path(&self.dir)).map_err(|e| e.to_string())? {
            None => Ok(None),
            Some(db) => db.load_branch_checkpoint(branch).map_err(|e| e.to_string()),
        }
    }

    fn branches(&mut self) -> Result<Vec<BranchInfo>, String> {
        let active = active_branch_name(&self.dir).map_err(|e| e.to_string())?;
        let mut map: std::collections::BTreeMap<String, BranchInfo> = std::collections::BTreeMap::new();
        let active_log = self.snapshot()?;
        map.insert(
            active.clone(),
            BranchInfo {
                name: active.clone(),
                head_rev: format!("{:016x}", active_log.materialize().doc.content_hash()),
                op_count: active_log.len() as u64,
            },
        );
        if let Some(store) = Store::open_existing(&self.dir).map_err(|e| e.to_string())? {
            for b in store.branches().map_err(|e| e.to_string())? {
                map.entry(b.name.clone()).or_insert(BranchInfo {
                    name: b.name,
                    head_rev: b.head_rev,
                    op_count: b.oplog_len,
                });
            }
        }
        if let Some(db) = SyncDb::open_existing(&store_path(&self.dir)).map_err(|e| e.to_string())? {
            for name in db.branch_names().map_err(|e| e.to_string())? {
                if name == active {
                    continue;
                }
                let log = db.load_branch_log(&name).map_err(|e| e.to_string())?;
                map.insert(
                    name.clone(),
                    BranchInfo {
                        name,
                        head_rev: format!("{:016x}", log.materialize().doc.content_hash()),
                        op_count: log.len() as u64,
                    },
                );
            }
        }
        Ok(map.into_values().collect())
    }

    fn catalogs(&mut self) -> Result<Vec<(String, Vec<u8>)>, String> {
        let root = self.dir.join("catalogs");
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{}: {e}", root.display())),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", root.display()))?;
            let path = entry.path();
            if path.is_dir() {
                let cat_json = path.join("catalog.json");
                if cat_json.is_file() {
                    if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                        let data = fs::read(&cat_json).map_err(|e| format!("{}: {e}", cat_json.display()))?;
                        out.push((name.to_string(), data));
                    }
                }
            } else if path.extension().and_then(|s| s.to_str()) == Some("json") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let data = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    out.push((stem.to_string(), data));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}

/// `bim sync serve <dir> --port <p> [--tls-cert <pem> --tls-key <pem>] [--auth-config <json>]`.
pub(crate) fn serve(dir: &Path, port: u16, config: ServerConfig, out: &mut dyn Write) -> Result<u8, CliError> {
    let mut backend = DirBackend { dir: dir.to_path_buf() };
    // Fail now, before announcing anything, if `dir` is not a usable project; and catch up any
    // edits made to it while no server ran.
    backend.snapshot().map_err(CliError::Input)?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| CliError::Input(format!("cannot listen on 127.0.0.1:{port}: {e}")))?;
    let port = listener.local_addr().map_err(|e| CliError::Input(format!("cannot read the listening port: {e}")))?.port();
    writeln!(out, "listening {port}")
        .and_then(|()| out.flush())
        .map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
    let error = bim_sync::server::serve_with_config(listener, backend, config);
    Err(CliError::Input(format!("the sync server stopped: {error}")))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use bim_doc::Op;
    use bim_sync::{vv_max, Stamp};

    use super::*;
    use crate::commands;
    use crate::ops::parse_line;
    use crate::testutil::TempDir;

    fn os(path: &Path) -> OsString {
        path.as_os_str().to_owned()
    }

    fn run(f: fn(&[OsString], &mut dyn Write) -> Result<u8, CliError>, args: &[OsString]) {
        f(args, &mut Vec::new()).unwrap();
    }

    /// An initialised project directory `name` under `tmp`.
    fn project(tmp: &TempDir, name: &str) -> PathBuf {
        let dir = tmp.path().join(name);
        run(commands::init, &[os(&dir)]);
        dir
    }

    fn apply(tmp: &TempDir, dir: &Path, text: &str) {
        let file = tmp.path().join(format!("ops-{}.txt", fs::read_dir(tmp.path()).unwrap().count()));
        fs::write(&file, text).unwrap();
        run(commands::apply, &[os(dir), os(&file)]);
    }

    fn hash(dir: &Path) -> u64 {
        Project::open(dir).unwrap().doc.content_hash()
    }

    fn journal(dir: &Path) -> Vec<u8> {
        fs::read(dir.join(OPLOG)).unwrap()
    }

    fn store(dir: &Path) -> Vec<u8> {
        fs::read(dir.join(STORE_FILE)).unwrap()
    }

    /// `bim sync <dir>` against a server whose state is `server`'s directory, without sockets: the
    /// same four steps as the protocol, in the same order.
    fn sync(dir: &Path, server: &mut DirBackend) -> Result<(), CliError> {
        let local = Local::load(dir)?;
        let snapshot = server.snapshot().map_err(CliError::Input)?;
        let for_client = snapshot.missing_for(&local.log.vv());
        let push = local.log.missing_for(&snapshot.vv());
        let mut known = vv_max(&local.log.vv(), &snapshot.vv());
        for op in &push {
            let held = known.entry(op.stamp.peer).or_insert(0);
            *held = (*held).max(op.stamp.counter);
        }
        let merged = server.merge(push).map_err(CliError::Input)?;
        let mut received = for_client;
        received.extend(merged.missing_for(&known));
        local.persist(received).map(|_| ())
    }

    const BASE: &str = "create L1 Level\nset L1 elevation num 0\ncreate L2 Level\nset L2 elevation num 3\n\
                        create W1 Wall\nset W1 level ref L1\nset W1 height num 3\n";

    fn assert_same(dirs: &[&Path]) {
        let reference = hash(dirs[0]);
        for dir in dirs {
            assert_eq!(hash(dir), reference, "{}", dir.display());
        }
    }

    #[test]
    fn a_create_is_three_edits_and_the_others_one() {
        for text in ["create w Wall", "create w x Wall", "set w h num 3", "delete w", "set w r ref w"] {
            let Ok(Some(line)) = parse_line(text) else { continue };
            let from_line: Vec<Op> = line.to_ops();
            let from_edits: Vec<Op> = line_to_sync(&line).iter().map(SyncOp::to_doc_op).collect();
            assert_eq!(from_line, from_edits, "{text}");
        }
        let line = parse_line(r#"{"op":"set","id":"w","key":"k","value":[1,true,"a b",{"ref":"z"}]}"#).unwrap().unwrap();
        let edits = line_to_sync(&line);
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].to_doc_op(), line.to_ops()[0]);
    }

    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n
        }
    }

    fn random_doc(rng: &mut Rng) -> Document {
        let mut doc = Document::new();
        for name in ["a", "b", "c", "d", "e"] {
            if rng.below(3) == 0 {
                continue;
            }
            let line = LineOp::Create { seed: name.into(), kind: ["Wall", "Slab"][rng.below(2)].into() };
            line.apply_to(&mut doc).unwrap();
            for key in ["h", "r", "t", "_name", "x"] {
                let value = match rng.below(7) {
                    0 => continue,
                    1 => LineValue::Num(-0.0),
                    2 => LineValue::Num(rng.below(3) as f64),
                    3 => LineValue::Text(["", "north", "two words", "ünï\n\"q\""][rng.below(4)].into()),
                    4 => LineValue::Ref(["a", "b", "ghost"][rng.below(3)].into()),
                    5 => LineValue::Bool(rng.below(2) == 0),
                    _ => LineValue::List(vec![LineValue::Num(1.5), LineValue::Ref("c".into()), LineValue::List(vec![])]),
                };
                // `_name` is set to a name that parses back to the entity half of the time.
                let value = if key == "_name" && rng.below(2) == 0 { LineValue::Text(name.into()) } else { value };
                LineOp::Set { seed: name.into(), key: key.into(), value }.apply_to(&mut doc).unwrap();
            }
        }
        doc
    }

    #[test]
    fn diff_ops_turns_any_document_into_any_other_through_journal_text() {
        let mut rng = Rng(42);
        let mut cases = 0;
        for _ in 0..400 {
            let (from, to) = (random_doc(&mut rng), random_doc(&mut rng));
            let name = |id: EntityId| ["a", "b", "c", "d", "e", "ghost"].iter().find(|n| EntityId::derive(n) == id).map_or_else(|| id.to_ulid_string(), |n| n.to_string());
            let lines = diff_ops(&from, &to, &name);
            // Through the journal text, as sync writes it: the journal of `from`, then the diff.
            let mut journal: String = diff_ops(&Document::new(), &from, &name).iter().map(|op| format!("{op}\n")).collect();
            journal.extend(lines.iter().map(|op| format!("{op}\n")));
            let replayed = Project::from_journal(Path::new("t"), journal).unwrap();
            // A document whose entity lacks `_name` or `_schema` cannot be written as a journal at
            // all (every create sets both); `persist` refuses such a merge, see below.
            let expressible = |doc: &Document| doc.entities().all(|e| e.props.contains_key(NAME_PROP) && e.props.contains_key(SCHEMA_PROP));
            if !expressible(&from) || !expressible(&to) {
                continue;
            }
            cases += 1;
            assert!(same_state(&replayed.doc, &to), "from {from:?}\nto {to:?}\nlines {lines:?}");
        }
        assert!(cases > 100, "only {cases} cases were checkable");
    }

    #[test]
    fn diff_ops_emits_nothing_for_equal_documents_and_the_minimum_otherwise() {
        let mut doc = Document::new();
        for text in ["create a Wall", "set a h num 1", "create b Wall", "set b h num 2"] {
            parse_line(text).unwrap().unwrap().apply_to(&mut doc).unwrap();
        }
        let name = |id: EntityId| if id == EntityId::derive("a") { "a".to_string() } else { "b".to_string() };
        assert!(diff_ops(&doc, &doc, &name).is_empty());
        let mut changed = doc.clone();
        parse_line("set a h num 5").unwrap().unwrap().apply_to(&mut changed).unwrap();
        parse_line("set a h2 num 6").unwrap().unwrap().apply_to(&mut changed).unwrap();
        let lines: Vec<String> = diff_ops(&doc, &changed, &name).iter().map(ToString::to_string).collect();
        assert_eq!(lines, ["set a h num 5.0", "set a h2 num 6.0"]);
        // A prop that disappeared cannot be unset: the entity is deleted and created again.
        let lines: Vec<String> = diff_ops(&changed, &doc, &name).iter().map(ToString::to_string).collect();
        assert_eq!(lines, ["delete a", "create a Wall", "set a h num 1.0"]);
        // -0.0 and 0.0 are different edits.
        let mut zero = doc.clone();
        parse_line("set a h num 0").unwrap().unwrap().apply_to(&mut zero).unwrap();
        let mut negative = doc.clone();
        parse_line("set a h num -0").unwrap().unwrap().apply_to(&mut negative).unwrap();
        let lines: Vec<String> = diff_ops(&zero, &negative, &name).iter().map(ToString::to_string).collect();
        assert_eq!(lines, ["set a h num -0.0"]);
        // A deleted entity, an added one, a kind change.
        let mut other = doc.clone();
        parse_line("delete b").unwrap().unwrap().apply_to(&mut other).unwrap();
        parse_line("create c Slab").unwrap().unwrap().apply_to(&mut other).unwrap();
        let name3 = |id: EntityId| ["a", "b", "c"].iter().find(|n| EntityId::derive(n) == id).unwrap().to_string();
        let lines: Vec<String> = diff_ops(&doc, &other, &name3).iter().map(ToString::to_string).collect();
        assert_eq!(lines.len(), 2);
        assert!(lines.contains(&"delete b".to_string()) && lines.contains(&"create c Slab".to_string()), "{lines:?}");
    }

    #[test]
    fn the_marks_find_the_tail_after_the_last_sync() {
        let project = |text: &str| Project::from_journal(Path::new("p"), text.to_string()).unwrap();
        let journal = "create a Wall\nset a h num 1.0\n";
        let p = project(&format!("{journal}set a h num 2.0\ncreate b Wall\n"));
        let mark = Mark::of(journal.as_bytes());
        assert_eq!(marked_ops(&p, mark), Some(2), "the marked part holds two ops");
        assert_eq!(marked_ops(&project(journal), mark), Some(2), "the journal is the marked one");
        assert_eq!(marked_ops(&p, Mark::of(b"")), Some(0), "an empty mark is a prefix of everything");
        assert_eq!(marked_ops(&p, Mark::of(b"create a Wal")), None, "a cut inside a line");
        assert_eq!(marked_ops(&p, Mark::of(b"create a Wall\nset a h num 9.0\n")), None, "a different journal");
        assert_eq!(marked_ops(&project("create a Wall\n"), mark), None, "a shorter journal");
        let blank_lines = project("create a Wall\n\n\nset a h num 1.0\n\n");
        assert_eq!(marked_ops(&blank_lines, Mark::of(b"create a Wall\n\n\n")), Some(1), "blank lines are not ops");
        // Marks survive their text form.
        assert_eq!(Mark::decode(&mark.encode()), Some(mark));
        for bad in ["", "1", "1:2", "x:0000000000000000", "1:zz", "1:0000000000000000:1", "-1:0000000000000000"] {
            assert_eq!(Mark::decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn three_peers_through_a_server_converge_and_a_converged_sync_writes_nothing() {
        let tmp = TempDir::new();
        let (s, a, b, c) = (project(&tmp, "s"), project(&tmp, "a"), project(&tmp, "b"), project(&tmp, "c"));
        let mut server = DirBackend { dir: s.clone() };
        apply(&tmp, &a, BASE);
        for dir in [&a, &b, &c] {
            sync(dir, &mut server).unwrap();
        }
        assert_same(&[&s, &a, &b, &c]);
        assert_eq!(journal(&a), BASE.replace("num 0\n", "num 0.0\n").replace("num 3\n", "num 3.0\n").as_bytes(), "A's journal was never rewritten");
        apply(&tmp, &a, "set W1 height num 3.5\ndelete L1\ncreate P1 Space\nset P1 name text lobby\n");
        apply(&tmp, &b, "set W1 height num 4\ncreate W2 Wall\nset W2 level ref L1\nset L2 elevation num 3.2\n");
        apply(&tmp, &c, "set W1 height num 5\nset W1 fire_rating text north\nset L1 elevation num 0.5\ncreate D1 Opening\nset D1 host ref W1\n");
        let (ha, hb, hc) = (hash(&a), hash(&b), hash(&c));
        assert!(ha != hb && hb != hc && ha != hc);
        for _ in 0..2 {
            for dir in [&c, &a, &b] {
                sync(dir, &mut server).unwrap();
            }
        }
        assert_same(&[&s, &a, &b, &c]);
        for dir in [&s, &a, &b, &c] {
            let project = Project::open(dir).unwrap();
            assert!(project.doc.get(EntityId::derive("L1")).is_none(), "the delete wins over the concurrent set");
            let mut dangling: Vec<_> =
                project.dangling().iter().map(|d| format!("{} {} {}", project.name(d.source), d.key, project.name(d.target))).collect();
            dangling.sort();
            assert_eq!(dangling, ["W1 level L1", "W2 level L1"], "{}", dir.display());
        }
        // A third pass: not a byte of any file changes.
        let before: Vec<_> = [&s, &a, &b, &c].iter().map(|d| (journal(d), store(d))).collect();
        for dir in [&a, &b, &c] {
            sync(dir, &mut server).unwrap();
        }
        let after: Vec<_> = [&s, &a, &b, &c].iter().map(|d| (journal(d), store(d))).collect();
        assert_eq!(before, after);
        // bim-store is in step with the journals.
        for dir in [&s, &a, &b, &c] {
            let project = Project::open(dir).unwrap();
            let state = Store::open_existing(dir).unwrap().unwrap().state().unwrap();
            assert_eq!(state.len(), project.doc.len(), "{}", dir.display());
        }
    }

    #[test]
    fn the_order_of_the_syncs_does_not_change_the_result() {
        let mut hashes = Vec::new();
        for order in [[0, 1, 2], [2, 0, 1], [1, 2, 0]] {
            let tmp = TempDir::new();
            let dirs: Vec<PathBuf> = ["s", "a", "b", "c"].iter().map(|n| project(&tmp, n)).collect();
            let mut server = DirBackend { dir: dirs[0].clone() };
            apply(&tmp, &dirs[1], BASE);
            for peer in 1..4 {
                sync(&dirs[peer], &mut server).unwrap();
            }
            // Peer ids differ between runs here; only the order-independence per run is checked, and
            // the closed-form winners (no ties are possible between different counters).
            apply(&tmp, &dirs[1], "set W1 height num 3.5\ndelete L1\n");
            apply(&tmp, &dirs[2], "set W1 height num 4\ncreate W2 Wall\nset W2 level ref L1\n");
            apply(&tmp, &dirs[3], "set W1 fire_rating text north\nset L1 elevation num 0.5\n");
            for _ in 0..2 {
                for &i in &order {
                    sync(&dirs[i + 1], &mut server).unwrap();
                }
            }
            let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
            assert_same(&refs);
            let p = Project::open(&dirs[1]).unwrap();
            assert_eq!(p.doc.get(EntityId::derive("W1")).unwrap().props["fire_rating"], Value::Text("north".into()));
            hashes.push(p.doc.get(EntityId::derive("W1")).unwrap().props["height"].clone());
        }
        // A tie on `height` (3.5 and 4 are both stamped at the same counter) goes to the larger
        // peer id, whichever order the peers synced in.
        assert!(hashes.iter().all(|h| matches!(h, Value::Num(x) if *x == 3.5 || *x == 4.0)));
    }

    #[test]
    fn a_sync_killed_before_the_journal_rename_is_repaired_by_the_next_one() {
        let tmp = TempDir::new();
        let (s, a, b) = (project(&tmp, "s"), project(&tmp, "a"), project(&tmp, "b"));
        let mut server = DirBackend { dir: s.clone() };
        apply(&tmp, &a, BASE);
        sync(&a, &mut server).unwrap();
        apply(&tmp, &b, "create extra Wall\nset extra height num 1\n");
        let b_before = journal(&b);
        sync(&b, &mut server).unwrap();
        let b_after = journal(&b);
        assert_ne!(b_before, b_after, "B received A's base");
        let log_len = Local::load(&b).unwrap().log.len();
        // Put the old journal back, as if the process had died between the transaction and the rename.
        fs::write(b.join(OPLOG), &b_before).unwrap();
        let reread = Local::load(&b).unwrap();
        assert!(reread.local.is_empty(), "the old journal is `journal_prev`: nothing in it is new");
        assert_eq!(reread.log.len(), log_len, "and nothing is stamped twice");
        drop(reread);
        sync(&b, &mut server).unwrap();
        assert_eq!(journal(&b), b_after, "the same merged journal is derived again");
        sync(&a, &mut server).unwrap();
        assert_same(&[&s, &a, &b]);
        assert_eq!(Local::load(&b).unwrap().log.len(), log_len, "still nothing stamped twice");
    }

    #[test]
    fn lines_applied_after_a_sync_are_the_next_tail_and_a_rewritten_journal_is_diffed() {
        let tmp = TempDir::new();
        let (s, a, b) = (project(&tmp, "s"), project(&tmp, "a"), project(&tmp, "b"));
        let mut server = DirBackend { dir: s.clone() };
        apply(&tmp, &a, BASE);
        sync(&a, &mut server).unwrap();
        sync(&b, &mut server).unwrap();
        let clock = Local::load(&a).unwrap().log.clock();
        apply(&tmp, &a, "set W1 height num 9\n");
        let local = Local::load(&a).unwrap();
        assert_eq!(local.local.len(), 1);
        assert_eq!(local.local[0].stamp.counter, clock + 1);
        drop(local);
        sync(&a, &mut server).unwrap();
        sync(&b, &mut server).unwrap();
        assert_same(&[&s, &a, &b]);
        // Somebody rewrites B's journal by hand: the difference becomes the edit.
        let rewritten = String::from_utf8(journal(&b)).unwrap().replace("height num 9.0", "height num 11.0") + "create fresh Slab\n";
        fs::write(b.join(OPLOG), rewritten).unwrap();
        assert_ne!(hash(&b), hash(&a));
        let local = Local::load(&b).unwrap();
        assert!(!local.local.is_empty());
        drop(local);
        sync(&b, &mut server).unwrap();
        sync(&a, &mut server).unwrap();
        assert_same(&[&s, &a, &b]);
        let a_doc = Project::open(&a).unwrap().doc;
        assert_eq!(a_doc.get(EntityId::derive("W1")).unwrap().props["height"], Value::Num(11.0));
        assert!(a_doc.get(EntityId::derive("fresh")).is_some());
    }

    #[test]
    fn a_project_that_predates_sync_gets_its_peer_at_the_first_successful_sync_only() {
        let tmp = TempDir::new();
        let (s, a) = (project(&tmp, "s"), tmp.path().join("old"));
        fs::create_dir(&a).unwrap();
        fs::write(a.join(OPLOG), BASE).unwrap();
        let loaded = Local::load(&a).unwrap();
        assert!(loaded.peer_is_new);
        assert!(!a.join(STORE_FILE).exists(), "loading creates nothing");
        let mut server = DirBackend { dir: s.clone() };
        drop(loaded);
        sync(&a, &mut server).unwrap();
        let again = Local::load(&a).unwrap();
        assert!(!again.peer_is_new);
        assert_eq!(hash(&a), hash(&s));
        // A store that exists but has no sync tables (it predates T3.3) is left alone until then.
        let b = tmp.path().join("old2");
        fs::create_dir(&b).unwrap();
        fs::write(b.join(OPLOG), "create z Wall\n").unwrap();
        Store::open_or_create(&b).unwrap();
        let before = store(&b);
        assert!(Local::load(&b).unwrap().peer_is_new);
        assert_eq!(store(&b), before);
        sync(&b, &mut server).unwrap();
        sync(&a, &mut server).unwrap();
        assert_same(&[&s, &a, &b]);
    }

    /// A random edit that is valid against `dir`'s current document: creates of names that are not
    /// live, sets and deletes of names that are.
    fn random_edit(rng: &mut Rng, dir: &Path) -> String {
        const POOL: [&str; 5] = ["a", "b", "c", "d", "e"];
        let doc = Project::open(dir).unwrap().doc;
        let mut alive: Vec<&str> = POOL.iter().copied().filter(|n| doc.get(EntityId::derive(n)).is_some()).collect();
        let mut text = String::new();
        for _ in 0..=rng.below(3) {
            let name = POOL[rng.below(POOL.len())];
            if alive.contains(&name) {
                if rng.below(6) == 0 {
                    text.push_str(&format!("delete {name}\n"));
                    alive.retain(|n| *n != name);
                } else {
                    let key = ["h", "r", "t"][rng.below(3)];
                    let value = match rng.below(3) {
                        0 => format!("num {}", [0.0, -0.0, 2.5, 1e21][rng.below(4)]),
                        1 => format!("text {}", ["x", "north", "ünï"][rng.below(3)]),
                        _ => format!("num {}", rng.below(5)),
                    };
                    text.push_str(&format!("set {name} {key} {value}\n"));
                }
            } else {
                text.push_str(&format!("create {name} Product\n"));
                alive.push(name);
            }
        }
        text
    }

    #[test]
    fn random_histories_with_crashes_converge_and_a_converged_sync_writes_nothing() {
        for seed in 1..=6u64 {
            let mut rng = Rng(seed * 7919);
            let tmp = TempDir::new();
            let dirs: Vec<PathBuf> = ["s", "p0", "p1", "p2"].iter().map(|n| project(&tmp, n)).collect();
            let mut server = DirBackend { dir: dirs[0].clone() };
            for step in 0..60 {
                let who = 1 + rng.below(3);
                match rng.below(10) {
                    0..=4 => {
                        let text = random_edit(&mut rng, &dirs[who]);
                        apply(&tmp, &dirs[who], &text);
                    }
                    5..=8 => {
                        let before = journal(&dirs[who]);
                        sync(&dirs[who], &mut server).unwrap_or_else(|e| panic!("seed {seed} step {step}: {e}"));
                        assert!(journal(&dirs[who]).starts_with(&before), "seed {seed} step {step}: a sync rewrote the journal");
                        // Sometimes the process dies before the journal rename: the old journal is back.
                        if rng.below(5) == 0 {
                            fs::write(dirs[who].join(OPLOG), before).unwrap();
                        }
                    }
                    _ => {
                        // The server directory is edited locally too.
                        let text = random_edit(&mut rng, &dirs[0]);
                        apply(&tmp, &dirs[0], &text);
                    }
                }
            }
            for _ in 0..3 {
                for dir in &dirs[1..] {
                    sync(dir, &mut server).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                }
            }
            let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
            assert_same(&refs);
            let before: Vec<_> = dirs.iter().map(|d| (journal(d), store(d))).collect();
            for dir in &dirs[1..] {
                sync(dir, &mut server).unwrap();
            }
            let after: Vec<_> = dirs.iter().map(|d| (journal(d), store(d))).collect();
            assert_eq!(before, after, "seed {seed}: a converged sync wrote something");
            // Every directory's journal replays to exactly the document the sync log stands for.
            let reference = Local::load(&dirs[0]).unwrap();
            for dir in &dirs {
                let local = Local::load(dir).unwrap();
                assert!(local.local.is_empty());
                assert_eq!(local.log.to_vec(), reference.log.to_vec(), "seed {seed}: logs differ in {}", dir.display());
                assert!(same_state(&local.log.materialize().doc, &Project::open(dir).unwrap().doc));
            }
        }
    }

    #[test]
    fn an_apply_that_lands_while_a_sync_runs_makes_the_sync_fail_and_is_merged_by_the_next_one() {
        let tmp = TempDir::new();
        let (s, a, b) = (project(&tmp, "s"), project(&tmp, "a"), project(&tmp, "b"));
        let mut server = DirBackend { dir: s.clone() };
        apply(&tmp, &a, BASE);
        sync(&a, &mut server).unwrap();
        apply(&tmp, &b, "create from-b Product\n");
        // B's sync reads its project, then an apply gets in before the sync writes.
        let local = Local::load(&b).unwrap();
        let snapshot = server.snapshot().unwrap();
        let received = snapshot.missing_for(&local.log.vv());
        apply(&tmp, &b, "set from-b h num 5\n");
        let store_before = store(&b);
        let Err(CliError::Input(message)) = local.persist(received) else { panic!("the sync ignored the apply") };
        assert!(message.contains("changed while this command was running"), "{message}");
        assert_eq!(store(&b), store_before, "nothing was written");
        assert!(String::from_utf8(journal(&b)).unwrap().ends_with("set from-b h num 5.0\n"), "the apply's line is intact");
        // The next sync takes everything in: the apply's line is a local edit, stamped after the merge.
        sync(&b, &mut server).unwrap();
        sync(&a, &mut server).unwrap();
        assert_same(&[&s, &a, &b]);
        let doc = Project::open(&a).unwrap().doc;
        assert_eq!(doc.get(EntityId::derive("from-b")).unwrap().props["h"], Value::Num(5.0));
    }

    #[test]
    fn a_merge_the_journal_cannot_express_is_refused_before_anything_is_written() {
        let tmp = TempDir::new();
        let a = project(&tmp, "a");
        let (journal_before, store_before) = (journal(&a), store(&a));
        // An entity that is created and nothing else: it would lack `_name` and `_schema`, which
        // every create in a journal sets.
        let bare = StampedOp { stamp: Stamp { counter: 1, peer: 99 }, op: SyncOp::Create { name: "bare".into(), kind: "Wall".into() } };
        let Err(CliError::Input(message)) = Local::load(&a).unwrap().persist(vec![bare]) else { panic!("a bare create merged") };
        assert!(message.contains("cannot be written to the journal"), "{message}");
        assert_eq!((journal(&a), store(&a)), (journal_before, store_before));
    }

    #[test]
    fn a_conflicting_history_is_refused_before_anything_is_written() {
        let tmp = TempDir::new();
        let (s, a) = (project(&tmp, "s"), project(&tmp, "a"));
        let mut server = DirBackend { dir: s.clone() };
        apply(&tmp, &a, "create x Product\n");
        sync(&a, &mut server).unwrap();
        // A copy of A made now shares its peer id; both then edit, and both try to sync.
        let copy = tmp.path().join("copy");
        fs::create_dir(&copy).unwrap();
        for file in [OPLOG, STORE_FILE] {
            fs::copy(a.join(file), copy.join(file)).unwrap();
        }
        apply(&tmp, &a, "set x h num 1\n");
        apply(&tmp, &copy, "set x h num 2\n");
        sync(&a, &mut server).unwrap();
        let (before_journal, before_store) = (journal(&copy), store(&copy));
        let local = Local::load(&copy).unwrap();
        let snapshot = server.snapshot().unwrap();
        let error = local.log.check_prefixes(&snapshot.summary()).unwrap_err();
        assert!(matches!(error, SyncError::Diverged(_)), "{error:?}");
        // And if the edits themselves were handed over, persist refuses them whole.
        let result = local.persist(snapshot.to_vec());
        let Err(CliError::Input(message)) = result else { panic!("{result:?}") };
        assert!(message.contains("carry the stamp"), "{message}");
        assert_eq!((journal(&copy), store(&copy)), (before_journal, before_store));
    }
}
