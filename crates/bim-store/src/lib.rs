//! `bim-store`: the SQLite store of a bim project, `<dir>/bim.sqlite`.
//!
//! The store holds, next to the project's text journal `doc.oplog`:
//!
//! * the **op log**: every op ever applied, content-addressed. An op's id ([`op_id`]) is the hash
//!   of its canonical text, so the same op has the same id wherever it is stored (`ops` maps an id
//!   to its text once; `oplog` lists the ids in apply order). Because the id is a function of the
//!   text alone, an op applied twice with byte-identical canonical text appears twice in `oplog`
//!   with one id;
//! * the **state**: the live document, entity by entity, prop by prop, in canonical text
//!   ([`encode_value`]);
//! * the **revisions**: for each [`Txn::record_revision`] the revision id (a content hash), its
//!   message, the stretch of the op log it closes, and a full snapshot of the document, so a
//!   revision diff never replays history. Revisions with the same id share one snapshot.
//!
//! # Transactions
//!
//! All writes go through one [`Txn`], an immediate SQLite transaction: it is all of it or none of
//! it, and a process killed halfway leaves the previous state (the next open rolls the hot
//! rollback journal back). The database uses the rollback journal (`journal_mode=DELETE`) with
//! `synchronous=FULL`, so when idle `bim.sqlite` is the only file and a committed transaction is
//! on disk.
//!
//! # The journal mark
//!
//! The store follows an external text journal and remembers how far it has read it, as a
//! [`JournalMark`]: the journal's length, the hash of its bytes and the number of ops in it. The
//! caller sets the mark in the same transaction that stores the journal's ops, and on the next
//! open compares it with the journal it finds to tell a store that is in step from one that is
//! behind (the journal grew) or unrelated (the journal was rewritten). Deciding what to do about
//! that is the caller's business; this crate only keeps the mark atomically with the rest.

#![forbid(unsafe_code)]

mod codec;
mod revision;
mod schema;

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bim_doc::{Entity, EntityId};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};

pub use codec::{bytes_hash, encode_value, entity_key, op_id};
pub use revision::{
    diff_rows, is_valid_branch_name, validate_branch_name, BranchRef, EntityRow, RevDiff, Revision,
    Rows, ACTIVE_BRANCH_KEY, DEFAULT_BRANCH, KIND_KEY,
};

/// File name of the store inside a project directory.
pub const STORE_FILE: &str = "bim.sqlite";

/// The schema version this crate reads and writes (v2 adds `tx_id` transaction grouping).
pub const SCHEMA_VERSION: &str = "2";

/// Monotonic identifier grouping ops applied in a single transaction (for compensating forward-op
/// undo/redo without truncating `doc.oplog`).
pub type TxId = i64;

/// Metadata and op entries of one grouped transaction stored in `bim.sqlite`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxGroup {
    pub tx_id: TxId,
    /// Transaction role (e.g. `"apply"`, `"undo"`, `"redo"`).
    pub kind: String,
    /// Optional referenced transaction id (for compensating undo/redo entries).
    pub target_tx_id: Option<TxId>,
    /// `oplog.seq` at the time the group was created.
    pub created_seq: i64,
    /// `(op_id, canonical_line)` entries belonging to this transaction in apply order.
    pub ops: Vec<(String, String)>,
}

/// How long a connection waits for another process's transaction before giving up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Why a store operation failed.
#[derive(Debug)]
pub enum StoreError {
    /// SQLite refused: the file is not a database, is locked, is read-only, the disk is full…
    Sqlite(rusqlite::Error),
    /// The file system refused.
    Io(io::Error),
    /// A well-formed revision id that no revision has.
    UnknownRevision(String),
    /// A branch name that does not exist in the store.
    UnknownBranch(String),
    /// A branch name that already exists in the store.
    BranchExists(String),
    /// A branch name that violates branch naming rules.
    InvalidBranch(String),
    /// The store holds something this crate cannot make sense of: a schema it does not know, a
    /// damaged mark, two different ops with one id.
    Corrupt(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "{e}"),
            StoreError::Io(e) => write!(f, "{e}"),
            StoreError::UnknownRevision(rev) => write!(f, "unknown revision `{rev}`"),
            StoreError::UnknownBranch(name) => write!(f, "unknown branch `{name}`"),
            StoreError::BranchExists(name) => write!(f, "branch `{name}` already exists"),
            StoreError::InvalidBranch(name) => write!(f, "invalid branch name `{name}`"),
            StoreError::Corrupt(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Sqlite(e) => Some(e),
            StoreError::Io(e) => Some(e),
            StoreError::UnknownRevision(_)
            | StoreError::UnknownBranch(_)
            | StoreError::BranchExists(_)
            | StoreError::InvalidBranch(_)
            | StoreError::Corrupt(_) => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

/// What the store last read of the text journal it follows. See the crate docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalMark {
    /// Length of the journal in bytes.
    pub len: u64,
    /// [`bytes_hash`] of the journal's bytes.
    pub hash: u64,
    /// Number of ops the journal holds.
    pub ops: u64,
}

impl JournalMark {
    /// The mark of the journal `bytes`, which holds `ops` ops.
    pub fn of(bytes: &[u8], ops: u64) -> JournalMark {
        JournalMark { len: bytes.len() as u64, hash: bytes_hash(bytes), ops }
    }

    /// The mark of an empty journal: what a new store starts with.
    pub fn empty() -> JournalMark {
        JournalMark::of(b"", 0)
    }
}

/// An open `bim.sqlite`.
pub struct Store {
    conn: Connection,
}

/// The path of the store inside `dir`.
///
/// SQLite is built to read a file name that starts with `file:` as a URI, so a relative project
/// directory with that name would silently open a different file; `./` takes the name out of the
/// URI syntax.
pub fn store_path(dir: &Path) -> PathBuf {
    let path = dir.join(STORE_FILE);
    if path.to_string_lossy().starts_with("file:") {
        Path::new(".").join(path)
    } else {
        path
    }
}

impl Store {
    /// Opens `<dir>/bim.sqlite`, creating the file and its tables if they are missing. A new store
    /// starts with the mark of an empty journal, no ops and no revisions; an existing one is left
    /// as it is.
    pub fn open_or_create(dir: &Path) -> Result<Store, StoreError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        Store::configure(Connection::open_with_flags(store_path(dir), flags)?)
    }

    /// Opens `<dir>/bim.sqlite` if it exists (`Ok(None)` if not), without creating anything. The
    /// connection is read-write all the same: it is what lets SQLite roll back the hot journal a
    /// killed process left behind.
    pub fn open_existing(dir: &Path) -> Result<Option<Store>, StoreError> {
        let path = store_path(dir);
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(StoreError::Corrupt("exists and is not a file".to_string())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        Store::configure(Connection::open_with_flags(path, flags)?).map(Some)
    }

    fn configure(mut conn: Connection) -> Result<Store, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // `journal_mode` answers with a row, which `execute_batch` drops.
        conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA synchronous = FULL; PRAGMA cache_size = -65536;")?;
        schema::ensure(&mut conn)?;
        Ok(Store { conn })
    }

    /// The mark the store holds.
    pub fn journal_mark(&self) -> Result<JournalMark, StoreError> {
        read_mark(&self.conn)
    }

    /// Begins a write transaction (`BEGIN IMMEDIATE`: it waits for other writers, and readers keep
    /// reading the old state). Dropping the [`Txn`] without [`Txn::commit`] rolls it back.
    pub fn transaction(&mut self) -> Result<Txn<'_>, StoreError> {
        Ok(Txn { tx: self.conn.transaction_with_behavior(TransactionBehavior::Immediate)? })
    }

    /// Every revision, oldest first.
    pub fn revisions(&self) -> Result<Vec<Revision>, StoreError> {
        revision::revisions(&self.conn)
    }

    /// What differs between two revisions: [`StoreError::UnknownRevision`] if the store has no
    /// revision with either id. A revision never differs from itself.
    pub fn diff(&self, rev_a: &str, rev_b: &str) -> Result<RevDiff, StoreError> {
        revision::diff(&self.conn, rev_a, rev_b)
    }

    /// The live state the store holds, by [`entity_key`]. Mainly for tests and tools: it is what
    /// the document looked like after the last transaction that updated it.
    pub fn state(&self) -> Result<Rows, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        revision::load_rows(
            &tx,
            "SELECT entity, name, kind FROM state_entities",
            "SELECT entity, key, value FROM state_props",
            &[],
        )
    }

    /// The highest recorded transaction-group id, if any.
    pub fn latest_tx_id(&self) -> Result<Option<TxId>, StoreError> {
        Ok(self.conn.query_row("SELECT MAX(tx_id) FROM tx_groups", [], |row| row.get(0))?)
    }

    /// Returns `(op_id, canonical_line)` for every op recorded under `tx_id`, in apply order.
    pub fn tx_ops(&self, tx_id: TxId) -> Result<Vec<(String, String)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT l.op_id, o.line FROM oplog l JOIN ops o ON o.id = l.op_id WHERE l.tx_id = ?1 ORDER BY l.seq",
        )?;
        let rows = stmt.query_map([tx_id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Returns every recorded transaction group in ascending `tx_id` order with its ops.
    pub fn transactions(&self) -> Result<Vec<TxGroup>, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let headers: Vec<(TxId, String, Option<TxId>, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT tx_id, kind, target_tx_id, created_seq FROM tx_groups ORDER BY tx_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let mut ops_stmt = tx.prepare(
            "SELECT l.op_id, o.line FROM oplog l JOIN ops o ON o.id = l.op_id WHERE l.tx_id = ?1 ORDER BY l.seq",
        )?;
        let mut out = Vec::with_capacity(headers.len());
        for (tx_id, kind, target_tx_id, created_seq) in headers {
            let rows = ops_stmt.query_map([tx_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let ops = rows.collect::<Result<Vec<_>, _>>()?;
            out.push(TxGroup { tx_id, kind, target_tx_id, created_seq, ops });
        }
        Ok(out)
    }

    /// Returns stored compensating `(undo_ops, redo_ops)` text for `tx_id`, if recorded.
    pub fn tx_delta(&self, tx_id: TxId) -> Result<Option<(String, String)>, StoreError> {
        read_tx_delta(&self.conn, tx_id)
    }

    /// Derives the active `(undo_stack, redo_stack)` from `tx_groups` in ascending `tx_id` order.
    /// The top (last element) of `undo_stack` is the next transaction to undo; the top (last
    /// element) of `redo_stack` is the next transaction to redo.
    pub fn tx_stack(&self) -> Result<(Vec<TxId>, Vec<TxId>), StoreError> {
        compute_tx_stack(&self.conn)
    }

    /// Returns the highest `oplog.seq` recorded under `tx_id`, if any.
    pub fn tx_end_seq(&self, tx_id: TxId) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row("SELECT MAX(seq) FROM oplog WHERE tx_id = ?1", [tx_id], |row| row.get(0))?)
    }

    /// Returns all canonical op lines in `oplog` with `seq <= upto`, in apply order.
    pub fn oplog_lines_up_to(&self, upto: i64) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT o.line FROM oplog l JOIN ops o ON o.id = l.op_id WHERE l.seq <= ?1 ORDER BY l.seq",
        )?;
        let rows = stmt.query_map([upto], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    // ---- Branches (lazy tables; backwards-compatible with existing stores) ----------------------

    /// Returns the active branch name (defaults to `"main"` when unset).
    pub fn active_branch(&self) -> Result<String, StoreError> {
        revision::active_branch(&self.conn)
    }

    /// Returns all recorded branches, sorted alphabetically by name.
    pub fn branches(&self) -> Result<Vec<BranchRef>, StoreError> {
        revision::branches(&self.conn)
    }

    /// Returns the recorded metadata for `name`, if it exists.
    pub fn branch(&self, name: &str) -> Result<Option<BranchRef>, StoreError> {
        revision::get_branch(&self.conn, name)
    }

    /// Creates a new named branch pointing at `from_rev` (both `head_rev` and `base_rev`).
    pub fn create_branch(&mut self, name: &str, from_rev: &str) -> Result<BranchRef, StoreError> {
        let txn = self.transaction()?;
        let created = txn.create_branch(name, from_rev, from_rev, 0)?;
        txn.commit()?;
        Ok(created)
    }

    /// Sets the active branch name in `meta`.
    pub fn set_active_branch(&mut self, name: &str) -> Result<(), StoreError> {
        let txn = self.transaction()?;
        txn.set_active_branch(name)?;
        txn.commit()
    }

    /// Updates `head_rev` for an existing branch.
    pub fn update_branch_head(&mut self, name: &str, head_rev: &str) -> Result<(), StoreError> {
        let txn = self.transaction()?;
        txn.update_branch_head(name, head_rev)?;
        txn.commit()
    }

    /// Loads the saved `doc.oplog` bytes for `name`, if present.
    pub fn branch_journal(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        revision::branch_journal(&self.conn, name)
    }

    /// Loads the saved common-ancestor `doc.oplog` bytes for `rev`, if present.
    pub fn branch_base_journal(&self, rev: &str) -> Result<Option<Vec<u8>>, StoreError> {
        revision::branch_base_journal(&self.conn, rev)
    }
}

/// A write transaction on a [`Store`]; see [`Store::transaction`].
pub struct Txn<'a> {
    tx: Transaction<'a>,
}

impl Txn<'_> {
    /// The mark the store holds, as of this transaction.
    pub fn journal_mark(&self) -> Result<JournalMark, StoreError> {
        read_mark(&self.tx)
    }

    /// Replaces the mark.
    pub fn set_journal_mark(&self, mark: JournalMark) -> Result<(), StoreError> {
        let mut put = self.tx.prepare_cached(
            "INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )?;
        put.execute(params!["journal_len", mark.len.to_string()])?;
        put.execute(params!["journal_hash", format!("{:016x}", mark.hash)])?;
        put.execute(params!["journal_ops", mark.ops.to_string()])?;
        Ok(())
    }

    /// Appends ops to the op log, in order, with no transaction group (`tx_id = NULL`). Each is
    /// given as its canonical text; its id is [`op_id`] of it. A text the store already has is not
    /// stored again, but still takes its place in the log. Two different texts with one id are an
    /// error ([`StoreError::Corrupt`]).
    pub fn append_ops<'s>(&self, canonical: impl IntoIterator<Item = &'s str>) -> Result<(), StoreError> {
        self.append_ops_inner(canonical, None)?;
        Ok(())
    }

    /// Appends ops grouped under a fresh [`TxId`] in `tx_groups` (for compensating forward-op
    /// undo/redo). Returns `Ok(None)` without creating a group when `canonical` yields no ops.
    pub fn append_tx_ops<'s>(
        &self,
        canonical: impl IntoIterator<Item = &'s str>,
        kind: &str,
        target_tx_id: Option<TxId>,
    ) -> Result<Option<TxId>, StoreError> {
        let lines: Vec<&'s str> = canonical.into_iter().collect();
        if lines.is_empty() {
            return Ok(None);
        }
        let created_seq: i64 =
            self.tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM oplog", [], |row| row.get(0))?;
        self.tx.execute(
            "INSERT INTO tx_groups(kind, target_tx_id, created_seq) VALUES(?1, ?2, ?3)",
            params![kind, target_tx_id, created_seq],
        )?;
        let tx_id = self.tx.last_insert_rowid();
        self.append_ops_inner(lines, Some(tx_id))?;
        Ok(Some(tx_id))
    }

    /// Records the compensating forward-op scripts (`undo_ops`, `redo_ops`) for `tx_id`.
    pub fn set_tx_delta(&self, tx_id: TxId, undo_ops: &str, redo_ops: &str) -> Result<(), StoreError> {
        self.tx.execute(
            "INSERT INTO tx_deltas(tx_id, undo_ops, redo_ops) VALUES(?1, ?2, ?3) \
             ON CONFLICT(tx_id) DO UPDATE SET undo_ops = excluded.undo_ops, redo_ops = excluded.redo_ops",
            params![tx_id, undo_ops, redo_ops],
        )?;
        Ok(())
    }

    /// Reads stored compensating `(undo_ops, redo_ops)` text for `tx_id` inside this transaction.
    pub fn tx_delta(&self, tx_id: TxId) -> Result<Option<(String, String)>, StoreError> {
        read_tx_delta(&self.tx, tx_id)
    }

    /// Derives the active `(undo_stack, redo_stack)` inside this transaction.
    pub fn tx_stack(&self) -> Result<(Vec<TxId>, Vec<TxId>), StoreError> {
        compute_tx_stack(&self.tx)
    }

    /// Reads `tx_groups.created_seq` for `tx_id` inside this transaction.
    pub fn tx_bounds(&self, tx_id: TxId) -> Result<Option<(i64, i64)>, StoreError> {
        let created_seq: Option<i64> = self
            .tx
            .query_row("SELECT created_seq FROM tx_groups WHERE tx_id = ?1", [tx_id], |row| row.get(0))
            .optional()?;
        let Some(created_seq) = created_seq else { return Ok(None) };
        let end_seq: Option<i64> =
            self.tx.query_row("SELECT MAX(seq) FROM oplog WHERE tx_id = ?1", [tx_id], |row| row.get(0))?;
        Ok(end_seq.map(|end| (created_seq, end)))
    }

    /// Returns all canonical op lines in `oplog` with `seq <= upto`, in apply order.
    pub fn oplog_lines_up_to(&self, upto: i64) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.tx.prepare(
            "SELECT o.line FROM oplog l JOIN ops o ON o.id = l.op_id WHERE l.seq <= ?1 ORDER BY l.seq",
        )?;
        let rows = stmt.query_map([upto], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn append_ops_inner<'s>(
        &self,
        canonical: impl IntoIterator<Item = &'s str>,
        tx_id: Option<TxId>,
    ) -> Result<(), StoreError> {
        let mut store = self.tx.prepare_cached("INSERT INTO ops(id, line) VALUES(?1, ?2) ON CONFLICT(id) DO NOTHING")?;
        let mut stored = self.tx.prepare_cached("SELECT line FROM ops WHERE id = ?1")?;
        let mut log = self.tx.prepare_cached("INSERT INTO oplog(op_id, tx_id) VALUES(?1, ?2)")?;
        for line in canonical {
            let id = op_id(line);
            if store.execute(params![id, line])? == 0 {
                let known: String = stored.query_row([&id], |row| row.get(0))?;
                if known != line {
                    return Err(StoreError::Corrupt(format!("op id {id} belongs to two different ops")));
                }
            }
            log.execute(params![id, tx_id])?;
        }
        Ok(())
    }

    /// Makes the state hold `entity` as it is now, under the shown name `name`: its old rows (if
    /// any) are replaced.
    pub fn put_entity(&self, name: &str, entity: &Entity) -> Result<(), StoreError> {
        let key = entity_key(entity.id);
        self.tx
            .prepare_cached(
                "INSERT INTO state_entities(entity, name, kind) VALUES(?1, ?2, ?3) \
                 ON CONFLICT(entity) DO UPDATE SET name = excluded.name, kind = excluded.kind",
            )?
            .execute(params![key, name, entity.kind])?;
        self.tx.prepare_cached("DELETE FROM state_props WHERE entity = ?1")?.execute([&key])?;
        let mut insert = self.tx.prepare_cached("INSERT INTO state_props(entity, key, value) VALUES(?1, ?2, ?3)")?;
        let mut text = String::new();
        for (prop, value) in &entity.props {
            text.clear();
            encode_value(value, &mut text);
            insert.execute(params![key, prop, text])?;
        }
        Ok(())
    }

    /// Removes `id` from the state.
    pub fn remove_entity(&self, id: EntityId) -> Result<(), StoreError> {
        let key = entity_key(id);
        self.tx.prepare_cached("DELETE FROM state_props WHERE entity = ?1")?.execute([&key])?;
        self.tx.prepare_cached("DELETE FROM state_entities WHERE entity = ?1")?.execute([&key])?;
        Ok(())
    }

    /// Empties the state (not the op log, not the revisions).
    pub fn clear_state(&self) -> Result<(), StoreError> {
        self.tx.execute_batch("DELETE FROM state_props; DELETE FROM state_entities;")?;
        Ok(())
    }

    /// Records a revision `rev` with `message`. Its ops are the op-log entries since the previous
    /// revision. `snapshot` lists the document's entities with their shown names; it is stored
    /// unless an earlier revision with the same id has stored one (equal ids mean equal content).
    /// Recording a revision with nothing new, or one that repeats an earlier id, is allowed.
    pub fn record_revision<'e>(
        &self,
        rev: &str,
        message: &str,
        snapshot: impl IntoIterator<Item = (String, &'e Entity)>,
    ) -> Result<(), StoreError> {
        let seen: bool = self.tx.query_row("SELECT EXISTS(SELECT 1 FROM revisions WHERE rev = ?1)", [rev], |row| row.get(0))?;
        let last_seq: i64 = self.tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM oplog", [], |row| row.get(0))?;
        self.tx.execute(
            "INSERT INTO revisions(rev, message, last_seq) VALUES(?1, ?2, ?3)",
            params![rev, message, last_seq],
        )?;
        if seen {
            return Ok(());
        }
        let mut entities = self.tx.prepare_cached("INSERT INTO snap_entities(rev, entity, name, kind) VALUES(?1, ?2, ?3, ?4)")?;
        let mut props = self.tx.prepare_cached("INSERT INTO snap_props(rev, entity, key, value) VALUES(?1, ?2, ?3, ?4)")?;
        let mut text = String::new();
        for (name, entity) in snapshot {
            let key = entity_key(entity.id);
            entities.execute(params![rev, key, name, entity.kind])?;
            for (prop, value) in &entity.props {
                text.clear();
                encode_value(value, &mut text);
                props.execute(params![rev, key, prop, text])?;
            }
        }
        Ok(())
    }

    // ---- Branches inside a write transaction ----------------------------------------------------

    /// Ensures the lazy branch tables exist inside this transaction.
    pub fn ensure_branch_tables(&self) -> Result<(), StoreError> {
        revision::ensure_branch_tables(&self.tx)
    }

    /// Returns the active branch name inside this transaction.
    pub fn active_branch(&self) -> Result<String, StoreError> {
        revision::active_branch(&self.tx)
    }

    /// Returns all recorded branches sorted alphabetically inside this transaction.
    pub fn branches(&self) -> Result<Vec<BranchRef>, StoreError> {
        revision::branches(&self.tx)
    }

    /// Returns the recorded metadata for `name` inside this transaction.
    pub fn branch(&self, name: &str) -> Result<Option<BranchRef>, StoreError> {
        revision::get_branch(&self.tx, name)
    }

    /// Creates a new named branch inside this transaction.
    pub fn create_branch(
        &self,
        name: &str,
        head_rev: &str,
        base_rev: &str,
        oplog_len: u64,
    ) -> Result<BranchRef, StoreError> {
        revision::create_branch(&self.tx, name, head_rev, base_rev, oplog_len)
    }

    /// Inserts or updates a branch ref (`head_rev`, `oplog_len`; preserving `base_rev` if already present).
    pub fn upsert_branch(
        &self,
        name: &str,
        head_rev: &str,
        base_rev: &str,
        oplog_len: u64,
    ) -> Result<(), StoreError> {
        revision::upsert_branch(&self.tx, name, head_rev, base_rev, oplog_len)
    }

    /// Sets the active branch name inside this transaction.
    pub fn set_active_branch(&self, name: &str) -> Result<(), StoreError> {
        revision::set_active_branch(&self.tx, name)
    }

    /// Updates `head_rev` for an existing branch inside this transaction.
    pub fn update_branch_head(&self, name: &str, head_rev: &str) -> Result<(), StoreError> {
        revision::update_branch_head(&self.tx, name, head_rev)
    }

    /// Updates `head_rev`, `oplog_len`, and saved journal bytes for an existing branch.
    pub fn update_branch_state(
        &self,
        name: &str,
        head_rev: &str,
        oplog_len: u64,
        journal: &[u8],
    ) -> Result<(), StoreError> {
        revision::update_branch_state(&self.tx, name, head_rev, oplog_len, journal)
    }

    /// Saves the `doc.oplog` bytes for `name` inside this transaction.
    pub fn save_branch_journal(&self, name: &str, journal: &[u8], oplog_len: u64) -> Result<(), StoreError> {
        revision::save_branch_journal(&self.tx, name, journal, oplog_len)
    }

    /// Loads the saved `doc.oplog` bytes for `name` inside this transaction.
    pub fn branch_journal(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        revision::branch_journal(&self.tx, name)
    }

    /// Stores a deduplicated base-journal snapshot keyed by `rev` inside this transaction.
    pub fn save_branch_base(&self, rev: &str, journal: &[u8]) -> Result<(), StoreError> {
        revision::save_branch_base(&self.tx, rev, journal)
    }

    /// Loads the saved base-journal snapshot for `rev` inside this transaction.
    pub fn branch_base_journal(&self, rev: &str) -> Result<Option<Vec<u8>>, StoreError> {
        revision::branch_base_journal(&self.tx, rev)
    }

    /// Commits: everything this transaction did becomes durable at once.
    pub fn commit(self) -> Result<(), StoreError> {
        Ok(self.tx.commit()?)
    }
}

/// Reads one `meta` value.
fn read_meta(conn: &Connection, key: &str) -> Result<String, StoreError> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| row.get(0))
        .optional()?
        .ok_or_else(|| StoreError::Corrupt(format!("the store lacks its `{key}` entry")))
}

fn read_mark(conn: &Connection) -> Result<JournalMark, StoreError> {
    let number = |key: &str| -> Result<u64, StoreError> {
        let text = read_meta(conn, key)?;
        text.parse().map_err(|_| StoreError::Corrupt(format!("the store's `{key}` entry is not a number: `{text}`")))
    };
    let hash = read_meta(conn, "journal_hash")?;
    Ok(JournalMark {
        len: number("journal_len")?,
        hash: u64::from_str_radix(&hash, 16)
            .map_err(|_| StoreError::Corrupt(format!("the store's `journal_hash` entry is not a hash: `{hash}`")))?,
        ops: number("journal_ops")?,
    })
}

fn read_tx_delta(conn: &Connection, tx_id: TxId) -> Result<Option<(String, String)>, StoreError> {
    Ok(conn
        .query_row("SELECT undo_ops, redo_ops FROM tx_deltas WHERE tx_id = ?1", [tx_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .optional()?)
}

fn compute_tx_stack(conn: &Connection) -> Result<(Vec<TxId>, Vec<TxId>), StoreError> {
    let mut stmt = conn.prepare("SELECT tx_id, kind, target_tx_id FROM tx_groups ORDER BY tx_id")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, TxId>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<TxId>>(2)?))
    })?;
    let mut undo_stack: Vec<TxId> = Vec::new();
    let mut redo_stack: Vec<TxId> = Vec::new();
    for row in rows {
        let (tx_id, kind, target_tx_id) = row?;
        match kind.as_str() {
            "apply" => {
                undo_stack.push(tx_id);
                redo_stack.clear();
            }
            "undo" => {
                if let Some(target) = target_tx_id {
                    if let Some(pos) = undo_stack.iter().rposition(|&id| id == target) {
                        undo_stack.remove(pos);
                        redo_stack.push(target);
                    }
                } else if let Some(popped) = undo_stack.pop() {
                    redo_stack.push(popped);
                }
            }
            "redo" => {
                if let Some(target) = target_tx_id {
                    if let Some(pos) = redo_stack.iter().rposition(|&id| id == target) {
                        redo_stack.remove(pos);
                        undo_stack.push(target);
                    }
                } else if let Some(popped) = redo_stack.pop() {
                    undo_stack.push(popped);
                }
            }
            _ => {}
        }
    }
    Ok((undo_stack, redo_stack))
}

#[cfg(test)]
mod tests;
