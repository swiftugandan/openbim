//! Named model branches, checkout isolation, and semantic 3-way merge review (`spec/cli.md`):
//!
//! * `bim branch <dir> [name] [--json]`
//! * `bim checkout <dir> <branch>`
//! * `bim merge <dir> <branch> [--review] [--clearance <m>] [--json]`
//!
//! Active branch state always lives in `<dir>/doc.oplog` + `sync_ops` so every existing command
//! (`apply`, `show`, `hash`, `solve`, `clash`, `validate`, `sync`, `compact`, `undo`, `redo`)
//! operates transparently on the checked-out branch. Inactive branches are stored in `bim.sqlite`
//! (`branches`, `branch_journals`, `sync_branch_ops`, `sync_branch_meta`,
//! `sync_branch_checkpoints`). Each non-`"main"` branch gets its own CRDT peer id so divergent
//! edits authored on one machine never collide on Lamport stamps and merge via pure CRDT set union.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::Path;

use bim_doc::{Document, EntityId, Op, Value};
use bim_model::clash::{clash, HardClash, SoftClash, DEFAULT_CLEARANCE};
use bim_model::{GeometryDiagnostic, Model, Session};
use bim_plugin::{EngineContext, Violation};
use bim_store::{
    store_path, validate_branch_name, BranchRef, Store, DEFAULT_BRANCH,
};
use bim_sync::{same_value, OpLog, StampedOp, SyncDb, SyncError};

use crate::commands::emit;
use crate::json;
use crate::ops::{LineOp, NAME_PROP};
use crate::project::{arch_rooms, io_error, replace_journal, Project, OPLOG};
use crate::store::store_error;
use crate::sync::{active_branch_name, diff_ops, name_of, sync_error, Local, Mark, CUR, PREV};
use crate::CliError;

type Outcome = Result<u8, CliError>;

/// `bim branch <dir> [name] [-c|--checkout] [--json]`: lists branches sorted alphabetically when
/// `name` is omitted; creates a named branch from the active branch's current state/`HEAD` otherwise.
pub(crate) fn branch(args: &[OsString], out: &mut dyn Write) -> Outcome {
    let usage = |what: &str| CliError::Usage(format!("`bim branch <dir> [name] [-c|--checkout] [--json]`: {what}"));
    let mut positional: Vec<OsString> = Vec::new();
    let mut as_json = false;
    let mut switch = false;
    for arg in args {
        if arg == "--json" {
            as_json = true;
        } else if arg == "-c" || arg == "--checkout" {
            switch = true;
        } else if arg.to_str().is_some_and(|s| s.starts_with('-')) {
            return Err(usage(&format!("unknown flag `{}`", arg.to_string_lossy())));
        } else {
            positional.push(arg.clone());
        }
    }
    match positional.as_slice() {
        [dir] if !switch => list_branches(Path::new(dir), as_json, out),
        [_dir] => Err(usage("`-c`/`--checkout` requires a branch name")),
        [dir, name] => {
            let name = name
                .to_str()
                .ok_or_else(|| CliError::Input(format!("branch name `{}` is not valid UTF-8", name.to_string_lossy())))?;
            create_branch(Path::new(dir), name, switch, as_json, out)
        }
        _ => Err(usage(&format!("expected 1 or 2 operands, got {}", positional.len()))),
    }
}

fn collect_branches(dir: &Path) -> Result<(String, Vec<(BranchRef, bool)>), CliError> {
    let project = Project::open(dir)?;
    let active = active_branch_name(dir)?;
    let live_head = format!("{:016x}", project.doc.content_hash());
    let live_len = project.ops.len() as u64;

    let mut map: BTreeMap<String, BranchRef> = BTreeMap::new();
    if let Some(store) = Store::open_existing(dir).map_err(|e| store_error(dir, e))? {
        for b in store.branches().map_err(|e| store_error(dir, e))? {
            map.insert(b.name.clone(), b);
        }
    }
    if let Some(db) = SyncDb::open_existing(&store_path(dir)).map_err(|e| sync_error(dir, e))? {
        for name in db.branch_names().map_err(|e| sync_error(dir, e))? {
            if !map.contains_key(&name) {
                let log = db.load_branch_log(&name).map_err(|e| sync_error(dir, e))?;
                if !log.is_empty() {
                    let head = format!("{:016x}", log.materialize().doc.content_hash());
                    map.insert(
                        name.clone(),
                        BranchRef {
                            name,
                            head_rev: head.clone(),
                            base_rev: head,
                            oplog_len: log.len() as u64,
                            created_at: 0,
                        },
                    );
                }
            }
        }
    }
    // Always include the active branch with live working-tree head and op count.
    map.entry(active.clone())
        .and_modify(|b| {
            b.head_rev = live_head.clone();
            b.oplog_len = live_len;
        })
        .or_insert_with(|| BranchRef {
            name: active.clone(),
            head_rev: live_head.clone(),
            base_rev: live_head,
            oplog_len: live_len,
            created_at: 0,
        });

    // Always include default "main" if implicitly present.
    if !map.contains_key(DEFAULT_BRANCH) {
        map.insert(
            DEFAULT_BRANCH.to_string(),
            BranchRef {
                name: DEFAULT_BRANCH.to_string(),
                head_rev: format!("{:016x}", Document::new().content_hash()),
                base_rev: format!("{:016x}", Document::new().content_hash()),
                oplog_len: 0,
                created_at: 0,
            },
        );
    }

    let entries = map
        .into_values()
        .map(|b| {
            let is_active = b.name == active;
            (b, is_active)
        })
        .collect();
    Ok((active, entries))
}

fn list_branches(dir: &Path, as_json: bool, out: &mut dyn Write) -> Outcome {
    let (_active, entries) = collect_branches(dir)?;
    if as_json {
        let mut s = String::from("[");
        for (i, (b, is_active)) in entries.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_branch_json(&mut s, b, *is_active);
        }
        s.push(']');
        emit(out, &s)?;
    } else {
        for (b, is_active) in entries {
            let marker = if is_active { '*' } else { ' ' };
            emit(out, &format!("{marker} {}", b.name))?;
        }
    }
    Ok(0)
}

fn create_branch(dir: &Path, name: &str, switch: bool, as_json: bool, out: &mut dyn Write) -> Outcome {
    validate_branch_name(name).map_err(|e| store_error(dir, e))?;
    let project = Project::open(dir)?;
    let active = active_branch_name(dir)?;
    if name == active {
        return Err(CliError::Input(format!("branch `{name}` already exists")));
    }
    // Check for existing branch ref before mutating anything.
    if let Some(store) = Store::open_existing(dir).map_err(|e| store_error(dir, e))? {
        if store.branch(name).map_err(|e| store_error(dir, e))?.is_some() {
            return Err(CliError::Input(format!("branch `{name}` already exists")));
        }
    }
    if let Some(db) = SyncDb::open_existing(&store_path(dir)).map_err(|e| sync_error(dir, e))? {
        let existing_ops = db.load_branch_log(name).map_err(|e| sync_error(dir, e))?;
        if !existing_ops.is_empty() {
            return Err(CliError::Input(format!("branch `{name}` already exists")));
        }
    }

    // Stamp pending local edits on the active branch first so the fork shares exact CRDT stamps.
    let local = Local::load(dir)?;
    let base_log = local.persist(Vec::new())?;
    let head_rev = format!("{:016x}", project.doc.content_hash());
    let oplog_len = project.ops.len() as u64;
    let journal_bytes = project.journal.as_bytes();
    let mark = Mark::of(journal_bytes).encode();

    // Persist parent/base snapshot and new branch metadata in bim-store.
    let mut store = Store::open_or_create(dir).map_err(|e| store_error(dir, e))?;
    let created = {
        let txn = store.transaction().map_err(|e| store_error(dir, e))?;
        txn.ensure_branch_tables().map_err(|e| store_error(dir, e))?;
        if txn.branch(&active).map_err(|e| store_error(dir, e))?.is_none() {
            txn.create_branch(&active, &head_rev, &head_rev, oplog_len)
                .map_err(|e| store_error(dir, e))?;
        } else {
            txn.update_branch_state(&active, &head_rev, oplog_len, journal_bytes)
                .map_err(|e| store_error(dir, e))?;
        }
        txn.save_branch_journal(&active, journal_bytes, oplog_len)
            .map_err(|e| store_error(dir, e))?;
        txn.save_branch_base(&head_rev, journal_bytes)
            .map_err(|e| store_error(dir, e))?;
        let b = txn
            .create_branch(name, &head_rev, &head_rev, oplog_len)
            .map_err(|e| store_error(dir, e))?;
        txn.save_branch_journal(name, journal_bytes, oplog_len)
            .map_err(|e| store_error(dir, e))?;
        txn.commit().map_err(|e| store_error(dir, e))?;
        b
    };
    drop(store);

    // Fork the active branch's OpLog and checkpoint into the new branch with a fresh peer id.
    let fail = |e: SyncError| sync_error(dir, e);
    let mut db = SyncDb::open_or_create(&store_path(dir)).map_err(fail)?;
    let parent_ckpt = db.load_checkpoint().map_err(fail)?;
    let mut new_peer = bim_sync::random_peer();
    let active_peer = db.branch_peer(&active).map_err(fail)?;
    if Some(new_peer) == active_peer {
        new_peer = new_peer.wrapping_add(1).max(1);
    }
    {
        let txn = db.transaction().map_err(fail)?;
        txn.replace_branch_ops_and_checkpoint(name, &base_log.to_vec(), parent_ckpt.as_ref())
            .map_err(fail)?;
        txn.set_branch_meta(name, CUR, &mark).map_err(fail)?;
        txn.set_branch_meta(name, PREV, &mark).map_err(fail)?;
        txn.set_branch_peer(name, new_peer).map_err(fail)?;
        txn.commit().map_err(fail)?;
    }
    drop(db);

    if switch {
        let mut sink = std::io::sink();
        checkout(&[dir.as_os_str().to_os_string(), OsString::from(name)], &mut sink)?;
    }

    if as_json {
        let mut s = String::new();
        write_branch_json(&mut s, &created, switch);
        emit(out, &s)?;
    } else {
        emit(out, &created.name)?;
    }
    Ok(0)
}

fn write_branch_json(out: &mut String, b: &BranchRef, active: bool) {
    out.push_str("{\"name\":");
    json::write_str(out, &b.name);
    out.push_str(",\"head_rev\":");
    json::write_str(out, &b.head_rev);
    out.push_str(",\"base_rev\":");
    json::write_str(out, &b.base_rev);
    out.push_str(&format!(",\"oplog_len\":{},\"active\":{}}}", b.oplog_len, active));
}

/// `bim checkout <dir> <branch>`: saves the active branch snapshot/oplog and switches the working
/// project head cleanly to `<branch>`.
pub(crate) fn checkout(args: &[OsString], _out: &mut dyn Write) -> Outcome {
    let usage = |what: &str| CliError::Usage(format!("`bim checkout <dir> <branch>`: {what}"));
    let [dir_os, target_os] = <&[OsString; 2]>::try_from(args)
        .map_err(|_| usage(&format!("takes 2 operands, got {}", args.len())))?;
    let dir = Path::new(dir_os);
    let target = target_os
        .to_str()
        .ok_or_else(|| CliError::Input(format!("branch name `{}` is not valid UTF-8", target_os.to_string_lossy())))?;
    validate_branch_name(target).map_err(|e| store_error(dir, e))?;

    let project = Project::open(dir)?;
    let active = active_branch_name(dir)?;
    if target == active {
        return Ok(0);
    }

    // Verify target exists in bim-store or sync_branch_ops (or is implicit default "main").
    let store_opt = Store::open_existing(dir).map_err(|e| store_error(dir, e))?;
    let target_ref = match &store_opt {
        Some(store) => store.branch(target).map_err(|e| store_error(dir, e))?,
        None => None,
    };
    let saved_journal = match &store_opt {
        Some(store) => store.branch_journal(target).map_err(|e| store_error(dir, e))?,
        None => None,
    };
    drop(store_opt);

    let fail = |e: SyncError| sync_error(dir, e);
    let sync_opt = SyncDb::open_existing(&store_path(dir)).map_err(fail)?;
    let target_sync_log = match &sync_opt {
        Some(db) => db.load_branch_log(target).map_err(fail)?,
        None => OpLog::new(),
    };
    let target_sync_exists = !target_sync_log.is_empty()
        || match &sync_opt {
            Some(db) => db.branch_meta(target, CUR).map_err(fail)?.is_some(),
            None => false,
        };
    drop(sync_opt);

    if target_ref.is_none() && saved_journal.is_none() && !target_sync_exists && target != DEFAULT_BRANCH {
        return Err(CliError::Input(format!("unknown branch `{target}`")));
    }

    // Stamp any pending edits on the current active branch before saving it.
    let local = Local::load(dir)?;
    let cur_log = local.persist(Vec::new())?;
    let cur_journal = project.journal.as_bytes().to_vec();
    let cur_head = format!("{:016x}", project.doc.content_hash());
    let cur_ops_len = project.ops.len() as u64;
    let cur_mark_str = Mark::of(&cur_journal).encode();

    // Load active branch checkpoint and target branch snapshot.
    let mut db = SyncDb::open_or_create(&store_path(dir)).map_err(fail)?;
    let cur_ckpt = db.load_checkpoint().map_err(fail)?;
    let cur_prev = db.meta(PREV).map_err(fail)?.unwrap_or_else(|| cur_mark_str.clone());
    let cur_cur = db.meta(CUR).map_err(fail)?.unwrap_or_else(|| cur_mark_str.clone());

    let target_ckpt = db.load_branch_checkpoint(target).map_err(fail)?;
    let target_journal_bytes = match saved_journal {
        Some(bytes) => bytes,
        None if !target_sync_log.is_empty() => {
            let mat = target_sync_log.materialize();
            let lines = diff_ops(&Document::new(), &mat.doc, &name_of(&mat, &project));
            let mut text = String::new();
            for line in &lines {
                text.push_str(&line.to_string());
                text.push('\n');
            }
            text.into_bytes()
        }
        None => Vec::new(),
    };
    let target_journal_str = String::from_utf8(target_journal_bytes.clone())
        .map_err(|_| CliError::Input(format!("branch `{target}` has a non-UTF-8 journal")))?;
    let target_proj = Project::from_journal(dir, target_journal_str)?;
    let target_head = format!("{:016x}", target_proj.doc.content_hash());
    let target_ops_len = target_proj.ops.len() as u64;
    let target_mark = Mark::of(&target_journal_bytes).encode();

    project.ensure_journal_writable()?;
    let journal_path = dir.join(OPLOG);
    if fs::read(&journal_path).map_err(|e| io_error(&journal_path, &e))? != cur_journal {
        return Err(CliError::Input(format!(
            "{}: changed while this command was running; run it again",
            journal_path.display()
        )));
    }

    let tgt_cur = db.branch_meta(target, CUR).map_err(fail)?.unwrap_or_else(|| target_mark.clone());
    let tgt_prev = db.branch_meta(target, PREV).map_err(fail)?.unwrap_or_else(|| tgt_cur.clone());

    // 1. Save active branch OpLog & swap active sync_ops to target in one SyncDb transaction.
    {
        let txn = db.transaction().map_err(fail)?;
        txn.replace_branch_ops_and_checkpoint(&active, &cur_log.to_vec(), cur_ckpt.as_ref())
            .map_err(fail)?;
        txn.set_branch_meta(&active, PREV, &cur_prev).map_err(fail)?;
        txn.set_branch_meta(&active, CUR, &cur_cur).map_err(fail)?;

        txn.replace_ops(&target_sync_log.to_vec()).map_err(fail)?;
        txn.set_checkpoint(target_ckpt.as_ref()).map_err(fail)?;
        txn.set_meta(CUR, &tgt_cur).map_err(fail)?;
        txn.set_meta(PREV, &tgt_prev).map_err(fail)?;
        txn.commit().map_err(fail)?;
    }
    drop(db);

    // 2. Replace doc.oplog atomically and update bim-store state + active_branch ref.
    replace_journal(dir, &target_journal_bytes).map_err(|e| io_error(&journal_path, &e))?;
    let mut store = Store::open_or_create(dir).map_err(|e| store_error(dir, e))?;
    let store_res = (|| -> Result<(), CliError> {
        let txn = store.transaction().map_err(|e| store_error(dir, e))?;
        txn.ensure_branch_tables().map_err(|e| store_error(dir, e))?;
        txn.upsert_branch(&active, &cur_head, &cur_head, cur_ops_len)
            .map_err(|e| store_error(dir, e))?;
        txn.save_branch_journal(&active, &cur_journal, cur_ops_len)
            .map_err(|e| store_error(dir, e))?;
        txn.upsert_branch(target, &target_head, &target_head, target_ops_len)
            .map_err(|e| store_error(dir, e))?;
        txn.save_branch_journal(target, &target_journal_bytes, target_ops_len)
            .map_err(|e| store_error(dir, e))?;
        txn.set_active_branch(target).map_err(|e| store_error(dir, e))?;
        txn.commit().map_err(|e| store_error(dir, e))?;
        Ok(())
    })();
    drop(store);
    if let Err(e) = store_res {
        let _ = replace_journal(dir, &cur_journal);
        return Err(e);
    }

    // Rebuild materialized entity tables in bim.sqlite to match target's doc.oplog.
    Project::open(dir)?.sync_store()?;
    Ok(0)
}

/// `bim merge <dir> <branch> [--review] [--clearance <m>] [--json]`.
pub(crate) fn merge(args: &[OsString], out: &mut dyn Write) -> Outcome {
    let usage = |what: &str| {
        CliError::Usage(format!(
            "`bim merge <dir> <branch> [--review] [--clearance <m>] [--json]`: {what}"
        ))
    };
    let mut positional: Vec<OsString> = Vec::new();
    let mut review = false;
    let mut as_json = false;
    let mut clearance = DEFAULT_CLEARANCE;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--review" {
            review = true;
        } else if arg == "--json" {
            as_json = true;
        } else if arg == "--clearance" {
            let value = rest.next().ok_or_else(|| usage("`--clearance` needs a number of metres"))?;
            clearance = value
                .to_str()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|x| x.is_finite() && *x >= 0.0)
                .ok_or_else(|| usage("`--clearance` must be a non-negative number"))?;
        } else if arg.to_str().is_some_and(|s| s.starts_with('-')) {
            return Err(usage(&format!("unknown flag `{}`", arg.to_string_lossy())));
        } else {
            positional.push(arg.clone());
        }
    }
    let [dir_os, branch_os] = <&[OsString; 2]>::try_from(positional.as_slice())
        .map_err(|_| usage(&format!("takes 2 operands, got {}", positional.len())))?;
    let dir = Path::new(dir_os);
    let source = branch_os
        .to_str()
        .ok_or_else(|| CliError::Input(format!("branch name `{}` is not valid UTF-8", branch_os.to_string_lossy())))?;
    validate_branch_name(source).map_err(|e| store_error(dir, e))?;

    // Read-only load of active branch (NEVER writes to disk before --review decision!).
    let local = Local::load(dir)?;
    let active = local.active_branch.clone();
    if source == active {
        return Err(CliError::Input(format!("cannot merge branch `{source}` into itself")));
    }

    // Load source branch metadata, journal, and OpLog (read-only).
    let fail = |e: SyncError| sync_error(dir, e);
    let store_opt = Store::open_existing(dir).map_err(|e| store_error(dir, e))?;
    let source_ref = match &store_opt {
        Some(store) => store.branch(source).map_err(|e| store_error(dir, e))?,
        None => None,
    };
    let source_journal = match &store_opt {
        Some(store) => store.branch_journal(source).map_err(|e| store_error(dir, e))?,
        None => None,
    };
    let stored_base_journal = match (&store_opt, &source_ref) {
        (Some(store), Some(bref)) => store.branch_base_journal(&bref.base_rev).map_err(|e| store_error(dir, e))?,
        _ => None,
    };
    drop(store_opt);

    let sync_opt = SyncDb::open_existing(&store_path(dir)).map_err(fail)?;
    let mut theirs_log = match &sync_opt {
        Some(db) => db.load_branch_log(source).map_err(fail)?,
        None => OpLog::new(),
    };
    let source_exists_in_sync = !theirs_log.is_empty()
        || match &sync_opt {
            Some(db) => db.branch_meta(source, CUR).map_err(fail)?.is_some(),
            None => false,
        };
    drop(sync_opt);

    if source_ref.is_none() && source_journal.is_none() && !source_exists_in_sync && source != DEFAULT_BRANCH {
        return Err(CliError::Input(format!("unknown branch `{source}`")));
    }

    // If `theirs_log` is empty (e.g. legacy/journal-only branch snapshot), stamp from its saved journal.
    if theirs_log.is_empty() {
        if let Some(bytes) = source_journal {
            if !bytes.is_empty() {
                let text = String::from_utf8(bytes)
                    .map_err(|_| CliError::Input(format!("branch `{source}` has a non-UTF-8 journal")))?;
                let parsed = Project::from_journal(dir, text)?;
                let temp_peer = bim_sync::random_peer();
                let sync_ops: Vec<_> = parsed.ops.iter().flat_map(line_to_sync_pub).collect();
                let stamped = theirs_log.stamp_local(temp_peer, sync_ops).map_err(fail)?;
                theirs_log.insert_all(stamped).map_err(fail)?;
            }
        }
    }

    // Compute CRDT set intersection (exact merge-base) and set union (deterministic LWW convergence).
    let common_log = intersect_logs(&local.log, &theirs_log);
    let mut merged_log = local.log.clone();
    merged_log.insert_new(theirs_log.to_vec()).map_err(fail)?;

    let before_doc = &local.project.doc;
    let theirs_mat = theirs_log.materialize();
    let merged_mat = merged_log.materialize();

    let base_doc = if !common_log.is_empty() {
        common_log.materialize().doc
    } else if let Some(bytes) = stored_base_journal {
        let text = String::from_utf8(bytes)
            .map_err(|_| CliError::Input("stored branch base journal is not valid UTF-8".to_string()))?;
        Project::from_journal(dir, text)?.doc
    } else {
        Document::new()
    };
    let base_rev = source_ref
        .as_ref()
        .map(|r| r.base_rev.clone())
        .unwrap_or_else(|| format!("{:016x}", base_doc.content_hash()));

    let names = build_name_map(before_doc, &theirs_mat.doc, &merged_mat.doc, &base_doc, &local.project);
    let report = compute_review_report(
        &active,
        source,
        &base_rev,
        &base_doc,
        before_doc,
        &theirs_mat.doc,
        &merged_mat.doc,
        &local.project.kinds,
        &names,
        clearance,
    );

    if review {
        if as_json {
            emit(out, &report.to_json())?;
        } else {
            emit(out, &report.to_text())?;
        }
        return Ok(u8::from(!report.clean));
    }

    // Apply the CRDT-unioned merge cleanly to the active branch.
    local.persist_merged(merged_log)?;
    if as_json {
        emit(out, &report.to_json())?;
    } else {
        emit(
            out,
            &format!(
                "merged {source} into {active}: {} -> {} (+{} -{} ~{})",
                report.before_hash,
                report.after_hash,
                report.entity_delta.added.len(),
                report.entity_delta.removed.len(),
                report.entity_delta.changed.len()
            ),
        )?;
    }
    Ok(0)
}

fn line_to_sync_pub(op: &LineOp) -> Vec<bim_sync::SyncOp> {
    use bim_sync::{SyncOp, SyncValue};
    fn sv(v: &crate::ops::LineValue) -> SyncValue {
        match v {
            crate::ops::LineValue::Num(x) => SyncValue::Num(*x),
            crate::ops::LineValue::Text(s) => SyncValue::Text(s.clone()),
            crate::ops::LineValue::Ref(s) => SyncValue::Ref(s.clone()),
            crate::ops::LineValue::Bool(b) => SyncValue::Bool(*b),
            crate::ops::LineValue::List(items) => SyncValue::List(items.iter().map(sv).collect()),
        }
    }
    match op {
        LineOp::Create { seed, kind } => vec![
            SyncOp::Create { name: seed.clone(), kind: kind.clone() },
            SyncOp::Set { name: seed.clone(), key: NAME_PROP.to_string(), value: SyncValue::Text(seed.clone()) },
            SyncOp::Set {
                name: seed.clone(),
                key: crate::ops::SCHEMA_PROP.to_string(),
                value: SyncValue::Num(f64::from(Document::SCHEMA_VERSION)),
            },
        ],
        LineOp::Set { seed, key, value } => {
            vec![SyncOp::Set { name: seed.clone(), key: key.clone(), value: sv(value) }]
        }
        LineOp::Delete { seed } => vec![SyncOp::Delete { name: seed.clone() }],
    }
}

fn intersect_logs(a: &OpLog, b: &OpLog) -> OpLog {
    let mut common = OpLog::new();
    let ops: Vec<StampedOp> = a
        .to_vec()
        .into_iter()
        .filter(|op| b.get(op.stamp) == Some(&op.op))
        .collect();
    let _ = common.insert_all(ops);
    common
}

fn build_name_map(
    before: &Document,
    theirs: &Document,
    after: &Document,
    base: &Document,
    project: &Project,
) -> HashMap<EntityId, String> {
    let mut map = project.names_map().clone();
    for doc in [base, before, theirs, after] {
        for e in doc.entities() {
            if let Some(Value::Text(name)) = e.props.get(NAME_PROP) {
                map.entry(e.id).or_insert_with(|| name.clone());
            }
        }
    }
    map
}

fn entity_label(id: EntityId, names: &HashMap<EntityId, String>) -> String {
    names.get(&id).cloned().unwrap_or_else(|| id.to_ulid_string())
}

// ---- Semantic 3-way review report -----------------------------------------------------------------

struct EntityDelta {
    added: Vec<String>,
    removed: Vec<String>,
    changed: Vec<(String, Vec<String>)>,
}

struct PropConflict {
    id: String,
    key: String,
    winner: String,
}

struct GeometryDelta {
    solids_before: usize,
    solids_after: usize,
    triangles_before: usize,
    triangles_after: usize,
    volume_before: f64,
    volume_after: f64,
    bbox_before: Option<[[f64; 3]; 2]>,
    bbox_after: Option<[[f64; 3]; 2]>,
    changed_solids: Vec<String>,
}

struct ClashDelta {
    hard_before: usize,
    hard_after: usize,
    soft_before: usize,
    soft_after: usize,
    new_hard: Vec<HardClash>,
    resolved_hard: Vec<HardClash>,
    new_soft: Vec<SoftClash>,
}

struct ViolationDelta {
    before: usize,
    after: usize,
    new: Vec<Violation>,
    resolved: Vec<Violation>,
}

struct DiagnosticDelta {
    before: usize,
    after: usize,
    new: Vec<GeometryDiagnostic>,
    resolved: Vec<GeometryDiagnostic>,
}

struct ReviewReport {
    active_branch: String,
    source_branch: String,
    base_rev: String,
    before_hash: String,
    after_hash: String,
    clean: bool,
    entity_delta: EntityDelta,
    branch_delta: EntityDelta,
    conflicts: Vec<PropConflict>,
    geometry_delta: GeometryDelta,
    clash_delta: ClashDelta,
    violation_delta: ViolationDelta,
    diagnostic_delta: DiagnosticDelta,
}

#[allow(clippy::too_many_arguments)]
fn compute_review_report(
    active_branch: &str,
    source_branch: &str,
    base_rev: &str,
    base_doc: &Document,
    before_doc: &Document,
    theirs_doc: &Document,
    after_doc: &Document,
    kinds: &bim_schema::KindRegistry,
    names: &HashMap<EntityId, String>,
    clearance: f64,
) -> ReviewReport {
    let entity_delta = diff_docs(before_doc, after_doc, names);
    let branch_delta = diff_docs(base_doc, theirs_doc, names);
    let conflicts = find_conflicts(active_branch, source_branch, base_doc, before_doc, theirs_doc, after_doc, names);

    // Incremental geometry compilation via bim-model::Session.
    let mut session = Session::from_document_with_kinds(before_doc, kinds);
    let before_model = session.model();
    let delta_ops = doc_delta_ops(before_doc, after_doc);
    let stats = session.apply(delta_ops);
    let after_model = session.model();

    let (triangles_before, volume_before, bbox_before) = model_metrics(&before_model);
    let (triangles_after, volume_after, bbox_after) = model_metrics(&after_model);
    let geometry_delta = GeometryDelta {
        solids_before: before_model.elements.len(),
        solids_after: after_model.elements.len(),
        triangles_before,
        triangles_after,
        volume_before,
        volume_after,
        bbox_before,
        bbox_after,
        changed_solids: stats.solids,
    };

    // Clash delta via bim-model::clash.
    let c_before = clash(before_doc, &before_model, clearance);
    let c_after = clash(after_doc, &after_model, clearance);
    let hard_before_pairs: BTreeSet<(&str, &str)> =
        c_before.hard.iter().map(|c| (c.a.as_str(), c.b.as_str())).collect();
    let hard_after_pairs: BTreeSet<(&str, &str)> =
        c_after.hard.iter().map(|c| (c.a.as_str(), c.b.as_str())).collect();
    let soft_before_pairs: BTreeSet<(&str, &str)> =
        c_before.soft.iter().map(|c| (c.a.as_str(), c.b.as_str())).collect();

    let new_hard: Vec<HardClash> = c_after
        .hard
        .iter()
        .filter(|c| !hard_before_pairs.contains(&(c.a.as_str(), c.b.as_str())))
        .cloned()
        .collect();
    let resolved_hard: Vec<HardClash> = c_before
        .hard
        .iter()
        .filter(|c| !hard_after_pairs.contains(&(c.a.as_str(), c.b.as_str())))
        .cloned()
        .collect();
    let new_soft: Vec<SoftClash> = c_after
        .soft
        .iter()
        .filter(|c| !soft_before_pairs.contains(&(c.a.as_str(), c.b.as_str())))
        .cloned()
        .collect();
    let clash_delta = ClashDelta {
        hard_before: c_before.hard.len(),
        hard_after: c_after.hard.len(),
        soft_before: c_before.soft.len(),
        soft_after: c_after.soft.len(),
        new_hard,
        resolved_hard,
        new_soft,
    };

    // Violation delta via bim-codes shipped packs.
    let v_before = collect_violations(before_doc, kinds, names);
    let v_after = collect_violations(after_doc, kinds, names);
    fn vkey(v: &Violation) -> (&str, &str, &str) {
        (v.rule.as_str(), v.entity.as_str(), v.message.as_str())
    }
    let vb_set: BTreeSet<_> = v_before.iter().map(vkey).collect();
    let va_set: BTreeSet<_> = v_after.iter().map(vkey).collect();
    let new_violations: Vec<Violation> = v_after.iter().filter(|v| !vb_set.contains(&vkey(v))).cloned().collect();
    let resolved_violations: Vec<Violation> = v_before.iter().filter(|v| !va_set.contains(&vkey(v))).cloned().collect();
    let violation_delta = ViolationDelta {
        before: v_before.len(),
        after: v_after.len(),
        new: new_violations,
        resolved: resolved_violations,
    };

    // GeometryDiagnostic delta.
    let db_set: BTreeSet<_> = before_model.diagnostics.iter().collect();
    let da_set: BTreeSet<_> = after_model.diagnostics.iter().collect();
    let new_diags: Vec<GeometryDiagnostic> = after_model
        .diagnostics
        .iter()
        .filter(|d| !db_set.contains(d))
        .cloned()
        .collect();
    let resolved_diags: Vec<GeometryDiagnostic> = before_model
        .diagnostics
        .iter()
        .filter(|d| !da_set.contains(d))
        .cloned()
        .collect();
    let diagnostic_delta = DiagnosticDelta {
        before: before_model.diagnostics.len(),
        after: after_model.diagnostics.len(),
        new: new_diags,
        resolved: resolved_diags,
    };

    let clean = clash_delta.new_hard.is_empty()
        && violation_delta.new.is_empty()
        && diagnostic_delta.new.is_empty();

    ReviewReport {
        active_branch: active_branch.to_string(),
        source_branch: source_branch.to_string(),
        base_rev: base_rev.to_string(),
        before_hash: format!("{:016x}", before_doc.content_hash()),
        after_hash: format!("{:016x}", after_doc.content_hash()),
        clean,
        entity_delta,
        branch_delta,
        conflicts,
        geometry_delta,
        clash_delta,
        violation_delta,
        diagnostic_delta,
    }
}

fn diff_docs(from: &Document, to: &Document, names: &HashMap<EntityId, String>) -> EntityDelta {
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    for e in to.entities() {
        match from.get(e.id) {
            None => added.push(entity_label(e.id, names)),
            Some(old) => {
                let mut keys: BTreeSet<&str> = BTreeSet::new();
                if old.kind != e.kind {
                    keys.insert("_kind");
                }
                for (k, v) in &old.props {
                    if e.props.get(k).is_none_or(|nv| !same_value(v, nv)) {
                        keys.insert(k.as_str());
                    }
                }
                for k in e.props.keys() {
                    if !old.props.contains_key(k) {
                        keys.insert(k.as_str());
                    }
                }
                if !keys.is_empty() {
                    changed.push((entity_label(e.id, names), keys.into_iter().map(str::to_string).collect()));
                }
            }
        }
    }
    for e in from.entities() {
        if to.get(e.id).is_none() {
            removed.push(entity_label(e.id, names));
        }
    }
    added.sort();
    removed.sort();
    changed.sort();
    EntityDelta { added, removed, changed }
}

fn find_conflicts(
    active: &str,
    source: &str,
    base: &Document,
    ours: &Document,
    theirs: &Document,
    merged: &Document,
    names: &HashMap<EntityId, String>,
) -> Vec<PropConflict> {
    let mut out = Vec::new();
    let mut all_ids: BTreeSet<EntityId> = BTreeSet::new();
    for doc in [base, ours, theirs] {
        for e in doc.entities() {
            all_ids.insert(e.id);
        }
    }
    for id in all_ids {
        let (b, o, t, m) = (base.get(id), ours.get(id), theirs.get(id), merged.get(id));
        let (Some(b), Some(o), Some(t)) = (b, o, t) else { continue };
        let mut keys: BTreeSet<&str> = BTreeSet::new();
        keys.extend(b.props.keys().map(String::as_str));
        keys.extend(o.props.keys().map(String::as_str));
        keys.extend(t.props.keys().map(String::as_str));
        for key in keys {
            if key.starts_with('_') {
                continue;
            }
            let (bv, ov, tv) = (b.props.get(key), o.props.get(key), t.props.get(key));
            let o_changed = !opt_same_value(bv, ov);
            let t_changed = !opt_same_value(bv, tv);
            if o_changed && t_changed && !opt_same_value(ov, tv) {
                let mv = m.and_then(|e| e.props.get(key));
                let winner = if opt_same_value(mv, tv) { source } else { active };
                out.push(PropConflict {
                    id: entity_label(id, names),
                    key: key.to_string(),
                    winner: winner.to_string(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.key.cmp(&b.key)));
    out
}

fn opt_same_value(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => same_value(x, y),
        _ => false,
    }
}

fn doc_delta_ops(from: &Document, to: &Document) -> Vec<Op> {
    let mut ops = Vec::new();
    for e in from.entities() {
        match to.get(e.id) {
            None => ops.push(Op::Delete { id: e.id }),
            Some(after) if after.kind != e.kind => {
                ops.push(Op::Delete { id: e.id });
                ops.push(Op::Create { id: after.id, kind: after.kind.clone() });
                for (k, v) in &after.props {
                    ops.push(Op::Set { id: after.id, key: k.clone(), value: v.clone() });
                }
            }
            Some(after) => {
                if e.props.keys().any(|k| !after.props.contains_key(k)) {
                    ops.push(Op::Delete { id: e.id });
                    ops.push(Op::Create { id: after.id, kind: after.kind.clone() });
                    for (k, v) in &after.props {
                        ops.push(Op::Set { id: after.id, key: k.clone(), value: v.clone() });
                    }
                } else {
                    for (k, v) in &after.props {
                        if e.props.get(k).is_none_or(|old| !same_value(old, v)) {
                            ops.push(Op::Set { id: after.id, key: k.clone(), value: v.clone() });
                        }
                    }
                }
            }
        }
    }
    for e in to.entities() {
        if from.get(e.id).is_none() {
            ops.push(Op::Create { id: e.id, kind: e.kind.clone() });
            for (k, v) in &e.props {
                ops.push(Op::Set { id: e.id, key: k.clone(), value: v.clone() });
            }
        }
    }
    ops
}

fn model_metrics(model: &Model) -> (usize, f64, Option<[[f64; 3]; 2]>) {
    let mut triangles = 0usize;
    let mut volume = 0.0f64;
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let mut any_bounds = false;
    for el in &model.elements {
        triangles += el.mesh.triangles.len();
        if el.mesh.is_closed() {
            volume += el.mesh.volume().abs();
        }
        if let Some((lo, hi)) = el.mesh.bounds() {
            any_bounds = true;
            min[0] = min[0].min(lo.x);
            min[1] = min[1].min(lo.y);
            min[2] = min[2].min(lo.z);
            max[0] = max[0].max(hi.x);
            max[1] = max[1].max(hi.y);
            max[2] = max[2].max(hi.z);
        }
    }
    let bbox = any_bounds.then_some([min, max]);
    (triangles, volume, bbox)
}

fn collect_violations(
    doc: &Document,
    kinds: &bim_schema::KindRegistry,
    names: &HashMap<EntityId, String>,
) -> Vec<Violation> {
    let ctx = EngineContext::new(doc)
        .with_names(names.clone())
        .with_kinds(kinds)
        .with_rooms_fn(arch_rooms);
    let mut out = Vec::new();
    let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();
    for rule_set in bim_codes::shipped() {
        if let Ok(violations) = rule_set.try_check(&ctx) {
            for v in violations {
                let key = (v.rule.clone(), v.entity.clone(), v.message.clone());
                if seen.insert(key) {
                    out.push(v);
                }
            }
        }
    }
    out
}

impl ReviewReport {
    fn to_json(&self) -> String {
        let mut s = String::from("{\"active_branch\":");
        json::write_str(&mut s, &self.active_branch);
        s.push_str(",\"branch\":");
        json::write_str(&mut s, &self.source_branch);
        s.push_str(",\"base_rev\":");
        json::write_str(&mut s, &self.base_rev);
        s.push_str(",\"before_hash\":");
        json::write_str(&mut s, &self.before_hash);
        s.push_str(",\"after_hash\":");
        json::write_str(&mut s, &self.after_hash);
        s.push_str(&format!(",\"clean\":{}", self.clean));

        s.push_str(",\"entity_delta\":");
        write_entity_delta_json(&mut s, &self.entity_delta);
        s.push_str(",\"branch_delta\":");
        write_entity_delta_json(&mut s, &self.branch_delta);

        s.push_str(",\"conflicts\":[");
        for (i, c) in self.conflicts.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"id\":");
            json::write_str(&mut s, &c.id);
            s.push_str(",\"key\":");
            json::write_str(&mut s, &c.key);
            s.push_str(",\"winner\":");
            json::write_str(&mut s, &c.winner);
            s.push('}');
        }
        s.push(']');

        let g = &self.geometry_delta;
        let solids_delta = g.solids_after as isize - g.solids_before as isize;
        let triangles_delta = g.triangles_after as isize - g.triangles_before as isize;
        let volume_delta = g.volume_after - g.volume_before;
        let bbox_changed = g.bbox_before != g.bbox_after;
        s.push_str(&format!(
            ",\"geometry_delta\":{{\"solids_before\":{},\"solids_after\":{},\"solids_delta\":{},\
             \"triangles_before\":{},\"triangles_after\":{},\"triangles_delta\":{},\
             \"volume_before\":",
            g.solids_before, g.solids_after, solids_delta, g.triangles_before, g.triangles_after, triangles_delta
        ));
        json::write_num(&mut s, g.volume_before);
        s.push_str(",\"volume_after\":");
        json::write_num(&mut s, g.volume_after);
        s.push_str(",\"volume_delta\":");
        json::write_num(&mut s, volume_delta);
        s.push_str(",\"bbox_before\":");
        write_bbox_json(&mut s, g.bbox_before);
        s.push_str(",\"bbox_after\":");
        write_bbox_json(&mut s, g.bbox_after);
        s.push_str(&format!(",\"bbox_changed\":{bbox_changed},\"changed_solids\":"));
        write_str_array(&mut s, g.changed_solids.iter().map(String::as_str));
        s.push('}');

        let c = &self.clash_delta;
        s.push_str(&format!(
            ",\"clash_delta\":{{\"hard_before\":{},\"hard_after\":{},\"soft_before\":{},\"soft_after\":{},\"new_hard\":[",
            c.hard_before, c.hard_after, c.soft_before, c.soft_after
        ));
        for (i, h) in c.new_hard.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_hard_clash_json(&mut s, h);
        }
        s.push_str("],\"resolved_hard\":[");
        for (i, h) in c.resolved_hard.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_hard_clash_json(&mut s, h);
        }
        s.push_str("],\"new_soft\":[");
        for (i, sc) in c.new_soft.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{\"a\":");
            json::write_str(&mut s, &sc.a);
            s.push_str(",\"b\":");
            json::write_str(&mut s, &sc.b);
            s.push_str(",\"distance\":");
            json::write_num(&mut s, sc.distance);
            s.push('}');
        }
        s.push_str("]}");

        let v = &self.violation_delta;
        s.push_str(&format!(
            ",\"violation_delta\":{{\"before\":{},\"after\":{},\"new\":[",
            v.before, v.after
        ));
        for (i, item) in v.new.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_violation_json(&mut s, item);
        }
        s.push_str("],\"resolved\":[");
        for (i, item) in v.resolved.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_violation_json(&mut s, item);
        }
        s.push_str("]}");

        let d = &self.diagnostic_delta;
        s.push_str(&format!(
            ",\"diagnostic_delta\":{{\"before\":{},\"after\":{},\"new\":[",
            d.before, d.after
        ));
        for (i, item) in d.new.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_diag_json(&mut s, item);
        }
        s.push_str("],\"resolved\":[");
        for (i, item) in d.resolved.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            write_diag_json(&mut s, item);
        }
        s.push_str("]}}");
        s
    }

    fn to_text(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "review merge {} -> {} (base {}, {} -> {}, clean: {})",
            self.source_branch, self.active_branch, self.base_rev, self.before_hash, self.after_hash, self.clean
        ));
        lines.push(format!(
            "entities: +{} -{} ~{}",
            self.entity_delta.added.len(),
            self.entity_delta.removed.len(),
            self.entity_delta.changed.len()
        ));
        let g = &self.geometry_delta;
        lines.push(format!(
            "geometry: solids {} -> {}, triangles {} -> {}, volume {:.6} -> {:.6}, changed_solids {}",
            g.solids_before,
            g.solids_after,
            g.triangles_before,
            g.triangles_after,
            g.volume_before,
            g.volume_after,
            g.changed_solids.len()
        ));
        let c = &self.clash_delta;
        lines.push(format!(
            "clashes: hard {} -> {} (+{} new, -{} resolved), soft {} -> {} (+{} new)",
            c.hard_before,
            c.hard_after,
            c.new_hard.len(),
            c.resolved_hard.len(),
            c.soft_before,
            c.soft_after,
            c.new_soft.len()
        ));
        let v = &self.violation_delta;
        lines.push(format!(
            "violations: {} -> {} (+{} new, -{} resolved)",
            v.before,
            v.after,
            v.new.len(),
            v.resolved.len()
        ));
        let d = &self.diagnostic_delta;
        lines.push(format!(
            "diagnostics: {} -> {} (+{} new, -{} resolved)",
            d.before,
            d.after,
            d.new.len(),
            d.resolved.len()
        ));
        lines.join("\n")
    }
}

fn write_str_array<'a>(out: &mut String, items: impl IntoIterator<Item = &'a str>) {
    out.push('[');
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        json::write_str(out, item);
    }
    out.push(']');
}

fn write_entity_delta_json(out: &mut String, d: &EntityDelta) {
    out.push_str("{\"added\":");
    write_str_array(out, d.added.iter().map(String::as_str));
    out.push_str(",\"removed\":");
    write_str_array(out, d.removed.iter().map(String::as_str));
    out.push_str(",\"changed\":[");
    for (i, (id, keys)) in d.changed.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        json::write_str(out, id);
        out.push_str(",\"keys\":");
        write_str_array(out, keys.iter().map(String::as_str));
        out.push('}');
    }
    out.push_str("]}");
}

fn write_bbox_json(out: &mut String, bbox: Option<[[f64; 3]; 2]>) {
    match bbox {
        None => out.push_str("null"),
        Some([lo, hi]) => {
            out.push_str("[[");
            json::write_num(out, lo[0]);
            out.push(',');
            json::write_num(out, lo[1]);
            out.push(',');
            json::write_num(out, lo[2]);
            out.push_str("],[");
            json::write_num(out, hi[0]);
            out.push(',');
            json::write_num(out, hi[1]);
            out.push(',');
            json::write_num(out, hi[2]);
            out.push_str("]]");
        }
    }
}

fn write_hard_clash_json(out: &mut String, h: &HardClash) {
    out.push_str("{\"a\":");
    json::write_str(out, &h.a);
    out.push_str(",\"b\":");
    json::write_str(out, &h.b);
    out.push_str(",\"volume\":");
    json::write_num(out, h.volume);
    out.push('}');
}

fn write_violation_json(out: &mut String, v: &Violation) {
    out.push_str("{\"rule\":");
    json::write_str(out, &v.rule);
    out.push_str(",\"entity\":");
    json::write_str(out, &v.entity);
    out.push_str(",\"message\":");
    json::write_str(out, &v.message);
    out.push_str(",\"measured\":");
    json::write_num(out, v.measured);
    out.push_str(",\"limit\":");
    json::write_num(out, v.limit);
    out.push('}');
}

fn write_diag_json(out: &mut String, d: &GeometryDiagnostic) {
    out.push_str("{\"entity\":");
    json::write_str(out, &d.entity);
    out.push_str(",\"code\":");
    json::write_str(out, &d.code);
    out.push_str(",\"prop\":");
    match &d.prop {
        Some(p) => json::write_str(out, p),
        None => out.push_str("null"),
    }
    out.push_str(",\"message\":");
    json::write_str(out, &d.message);
    out.push('}');
}
