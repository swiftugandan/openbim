//! Revisions: what `bim log` lists and what `bim diff <dir> <revA> <revB>` compares.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::types::ToSql;
use rusqlite::{params, Connection};

use crate::StoreError;

/// A recorded revision, as `bim log` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    /// The revision id: the content hash of the document when it was recorded, 16 hex digits.
    pub rev: String,
    /// The message given to `bim commit`.
    pub message: String,
    /// Ids of the ops recorded since the previous revision, in apply order. An op that was applied
    /// twice with the same canonical text has the same id both times, so an id can repeat.
    pub ops: Vec<String>,
}

/// One entity of a state or a snapshot: its shown name, its kind and its props in canonical text
/// (see [`crate::encode_value`]), keyed by prop name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityRow {
    /// The name the entity is shown under (its `_name` prop).
    pub name: String,
    /// The entity's kind.
    pub kind: String,
    /// Props by key, values in canonical text.
    pub props: BTreeMap<String, String>,
}

/// Entities by [`crate::entity_key`].
pub type Rows = BTreeMap<String, EntityRow>;

/// The difference between two revisions, entities named by [`EntityRow::name`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RevDiff {
    /// Entities only the second revision has, sorted.
    pub added: Vec<String>,
    /// Entities only the first revision has, sorted.
    pub removed: Vec<String>,
    /// Entities both have whose kind or props differ, sorted by name, each with the sorted keys
    /// that differ: present on one side only, or on both with different values. A changed kind is
    /// reported as the key `_kind`.
    pub changed: Vec<(String, Vec<String>)>,
}

impl RevDiff {
    /// True when the two revisions hold the same entities, kinds and props.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// The key `diff` reports when an entity's kind changed.
pub const KIND_KEY: &str = "_kind";

/// Compares two snapshots. Entities are matched by key (their id), not by name.
pub fn diff_rows(a: &Rows, b: &Rows) -> RevDiff {
    let mut diff = RevDiff::default();
    for (key, after) in b {
        let Some(before) = a.get(key) else {
            diff.added.push(after.name.clone());
            continue;
        };
        let mut keys: BTreeSet<&str> = BTreeSet::new();
        if before.kind != after.kind {
            keys.insert(KIND_KEY);
        }
        for (k, v) in &before.props {
            if after.props.get(k) != Some(v) {
                keys.insert(k);
            }
        }
        keys.extend(after.props.keys().filter(|k| !before.props.contains_key(*k)).map(String::as_str));
        if !keys.is_empty() {
            diff.changed.push((after.name.clone(), keys.into_iter().map(str::to_string).collect()));
        }
    }
    diff.removed.extend(a.iter().filter(|(key, _)| !b.contains_key(*key)).map(|(_, e)| e.name.clone()));
    diff.added.sort();
    diff.removed.sort();
    diff.changed.sort();
    diff
}

/// Reads the entity rows of `entities_sql` and the prop rows of `props_sql`, both bound to `args`.
pub(crate) fn load_rows(
    conn: &Connection,
    entities_sql: &str,
    props_sql: &str,
    args: &[&dyn ToSql],
) -> Result<Rows, StoreError> {
    let mut rows = Rows::new();
    let mut stmt = conn.prepare(entities_sql)?;
    let mut found = stmt.query(args)?;
    while let Some(row) = found.next()? {
        let (key, name, kind): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        rows.insert(key, EntityRow { name, kind, props: BTreeMap::new() });
    }
    let mut stmt = conn.prepare(props_sql)?;
    let mut found = stmt.query(args)?;
    while let Some(row) = found.next()? {
        let (key, prop, value): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let Some(entity) = rows.get_mut(&key) else {
            return Err(StoreError::Corrupt(format!("a prop row names the unknown entity {key}")));
        };
        entity.props.insert(prop, value);
    }
    Ok(rows)
}

/// The snapshot recorded for `rev`.
fn snapshot(conn: &Connection, rev: &str) -> Result<Rows, StoreError> {
    load_rows(
        conn,
        "SELECT entity, name, kind FROM snap_entities WHERE rev = ?1",
        "SELECT entity, key, value FROM snap_props WHERE rev = ?1",
        &[&rev],
    )
}

fn revision_exists(conn: &Connection, rev: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM revisions WHERE rev = ?1)", [rev], |row| row.get(0))?)
}

/// `Store::revisions`: every revision, oldest first, each with the ops recorded since the one before.
pub(crate) fn revisions(conn: &Connection) -> Result<Vec<Revision>, StoreError> {
    // One read transaction, so a concurrent commit cannot show up halfway.
    let tx = conn.unchecked_transaction()?;
    let rows: Vec<(String, String, i64)> = {
        let mut stmt = tx.prepare("SELECT rev, message, last_seq FROM revisions ORDER BY seq")?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        mapped.collect::<Result<_, _>>()?
    };
    let mut ops = tx.prepare("SELECT op_id FROM oplog WHERE seq > ?1 AND seq <= ?2 ORDER BY seq")?;
    let mut out = Vec::with_capacity(rows.len());
    let mut previous = 0;
    for (rev, message, last_seq) in rows {
        let ids = ops.query_map(params![previous, last_seq], |row| row.get::<_, String>(0))?;
        out.push(Revision { rev, message, ops: ids.collect::<Result<_, _>>()? });
        previous = last_seq;
    }
    Ok(out)
}

/// `Store::diff`.
pub(crate) fn diff(conn: &Connection, rev_a: &str, rev_b: &str) -> Result<RevDiff, StoreError> {
    let tx = conn.unchecked_transaction()?;
    for rev in [rev_a, rev_b] {
        if !revision_exists(&tx, rev)? {
            return Err(StoreError::UnknownRevision(rev.to_string()));
        }
    }
    if rev_a == rev_b {
        return Ok(RevDiff::default());
    }
    Ok(diff_rows(&snapshot(&tx, rev_a)?, &snapshot(&tx, rev_b)?))
}

// ---- Branches (lazy tables; backwards-compatible with existing stores) ----------------------------

/// The default active branch name when `meta.active_branch` is unset.
pub const DEFAULT_BRANCH: &str = "main";

/// The `meta` key holding the active branch name.
pub const ACTIVE_BRANCH_KEY: &str = "active_branch";

/// Persistent ref metadata for one named model branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRef {
    /// Branch name (e.g. `"main"`, `"arch"`, `"feat/roof"`).
    pub name: String,
    /// Content hash (16 lowercase hex digits) of the branch's head state.
    pub head_rev: String,
    /// Content hash (16 lowercase hex digits) of the common-ancestor fork state.
    pub base_rev: String,
    /// Number of ops in the branch's journal at the last recorded update.
    pub oplog_len: u64,
    /// Unix timestamp (seconds) when the branch ref was created.
    pub created_at: i64,
}

/// Returns `true` when `name` is a valid branch name:
/// non-empty, ≤128 bytes, ASCII alphanumeric plus `-`, `_`, `/`, `.`, with no leading/trailing
/// `/` or `.`, no `..`, and no `//`.
pub fn is_valid_branch_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 {
        return false;
    }
    if name.starts_with('/') || name.ends_with('/') || name.starts_with('.') || name.ends_with('.') {
        return false;
    }
    if name.starts_with('-') || name.contains("..") || name.contains("//") {
        return false;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.'))
}

/// Validates `name`, returning [`StoreError::InvalidBranch`] if it is unusable.
pub fn validate_branch_name(name: &str) -> Result<(), StoreError> {
    if is_valid_branch_name(name) {
        Ok(())
    } else {
        Err(StoreError::InvalidBranch(name.to_string()))
    }
}

const BRANCH_TABLES: &str = "
CREATE TABLE IF NOT EXISTS branches(
    name TEXT PRIMARY KEY,
    head_rev TEXT NOT NULL,
    base_rev TEXT NOT NULL,
    oplog_len INTEGER NOT NULL,
    created_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS branch_journals(
    name TEXT PRIMARY KEY,
    journal BLOB NOT NULL,
    oplog_len INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS branch_bases(
    rev TEXT PRIMARY KEY,
    journal BLOB NOT NULL
) WITHOUT ROWID;
";

pub(crate) fn ensure_branch_tables(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(BRANCH_TABLES)?;
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )?)
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn active_branch(conn: &Connection) -> Result<String, StoreError> {
    use rusqlite::OptionalExtension;
    let found: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [ACTIVE_BRANCH_KEY], |row| row.get(0))
        .optional()?;
    Ok(found.unwrap_or_else(|| DEFAULT_BRANCH.to_string()))
}

pub(crate) fn branches(conn: &Connection) -> Result<Vec<BranchRef>, StoreError> {
    if !table_exists(conn, "branches")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT name, head_rev, base_rev, oplog_len, created_at FROM branches ORDER BY name",
    )?;
    let rows = stmt.query_map([], |row| {
        let oplog_len: i64 = row.get(3)?;
        Ok(BranchRef {
            name: row.get(0)?,
            head_rev: row.get(1)?,
            base_rev: row.get(2)?,
            oplog_len: u64::try_from(oplog_len).unwrap_or(0),
            created_at: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn get_branch(conn: &Connection, name: &str) -> Result<Option<BranchRef>, StoreError> {
    use rusqlite::OptionalExtension;
    if !table_exists(conn, "branches")? {
        return Ok(None);
    }
    let found = conn
        .query_row(
            "SELECT name, head_rev, base_rev, oplog_len, created_at FROM branches WHERE name = ?1",
            [name],
            |row| {
                let oplog_len: i64 = row.get(3)?;
                Ok(BranchRef {
                    name: row.get(0)?,
                    head_rev: row.get(1)?,
                    base_rev: row.get(2)?,
                    oplog_len: u64::try_from(oplog_len).unwrap_or(0),
                    created_at: row.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(found)
}

pub(crate) fn create_branch(
    conn: &Connection,
    name: &str,
    head_rev: &str,
    base_rev: &str,
    oplog_len: u64,
) -> Result<BranchRef, StoreError> {
    validate_branch_name(name)?;
    ensure_branch_tables(conn)?;
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM branches WHERE name = ?1)",
        [name],
        |row| row.get(0),
    )?;
    if exists {
        return Err(StoreError::BranchExists(name.to_string()));
    }
    let created_at = unix_now();
    let len_i64 = i64::try_from(oplog_len).unwrap_or(i64::MAX);
    conn.execute(
        "INSERT INTO branches(name, head_rev, base_rev, oplog_len, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
        params![name, head_rev, base_rev, len_i64, created_at],
    )?;
    Ok(BranchRef {
        name: name.to_string(),
        head_rev: head_rev.to_string(),
        base_rev: base_rev.to_string(),
        oplog_len,
        created_at,
    })
}

pub(crate) fn upsert_branch(
    conn: &Connection,
    name: &str,
    head_rev: &str,
    base_rev: &str,
    oplog_len: u64,
) -> Result<(), StoreError> {
    validate_branch_name(name)?;
    ensure_branch_tables(conn)?;
    let len_i64 = i64::try_from(oplog_len).unwrap_or(i64::MAX);
    let created_at = unix_now();
    conn.execute(
        "INSERT INTO branches(name, head_rev, base_rev, oplog_len, created_at) VALUES(?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(name) DO UPDATE SET head_rev = excluded.head_rev, oplog_len = excluded.oplog_len",
        params![name, head_rev, base_rev, len_i64, created_at],
    )?;
    Ok(())
}

pub(crate) fn set_active_branch(conn: &Connection, name: &str) -> Result<(), StoreError> {
    validate_branch_name(name)?;
    if name != DEFAULT_BRANCH {
        if get_branch(conn, name)?.is_none() {
            return Err(StoreError::UnknownBranch(name.to_string()));
        }
    }
    conn.execute(
        "INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![ACTIVE_BRANCH_KEY, name],
    )?;
    Ok(())
}

pub(crate) fn update_branch_head(conn: &Connection, name: &str, head_rev: &str) -> Result<(), StoreError> {
    validate_branch_name(name)?;
    ensure_branch_tables(conn)?;
    let changed = conn.execute(
        "UPDATE branches SET head_rev = ?2 WHERE name = ?1",
        params![name, head_rev],
    )?;
    if changed == 0 {
        return Err(StoreError::UnknownBranch(name.to_string()));
    }
    Ok(())
}

pub(crate) fn update_branch_state(
    conn: &Connection,
    name: &str,
    head_rev: &str,
    oplog_len: u64,
    journal: &[u8],
) -> Result<(), StoreError> {
    validate_branch_name(name)?;
    ensure_branch_tables(conn)?;
    let len_i64 = i64::try_from(oplog_len).unwrap_or(i64::MAX);
    let changed = conn.execute(
        "UPDATE branches SET head_rev = ?2, oplog_len = ?3 WHERE name = ?1",
        params![name, head_rev, len_i64],
    )?;
    if changed == 0 {
        return Err(StoreError::UnknownBranch(name.to_string()));
    }
    save_branch_journal(conn, name, journal, oplog_len)?;
    Ok(())
}

pub(crate) fn save_branch_journal(
    conn: &Connection,
    name: &str,
    journal: &[u8],
    oplog_len: u64,
) -> Result<(), StoreError> {
    validate_branch_name(name)?;
    ensure_branch_tables(conn)?;
    let len_i64 = i64::try_from(oplog_len).unwrap_or(i64::MAX);
    conn.execute(
        "INSERT INTO branch_journals(name, journal, oplog_len) VALUES(?1, ?2, ?3) \
         ON CONFLICT(name) DO UPDATE SET journal = excluded.journal, oplog_len = excluded.oplog_len",
        params![name, journal, len_i64],
    )?;
    Ok(())
}

pub(crate) fn branch_journal(conn: &Connection, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
    use rusqlite::OptionalExtension;
    if !table_exists(conn, "branch_journals")? {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT journal FROM branch_journals WHERE name = ?1", [name], |row| row.get(0))
        .optional()?)
}

pub(crate) fn save_branch_base(conn: &Connection, rev: &str, journal: &[u8]) -> Result<(), StoreError> {
    ensure_branch_tables(conn)?;
    conn.execute(
        "INSERT OR IGNORE INTO branch_bases(rev, journal) VALUES(?1, ?2)",
        params![rev, journal],
    )?;
    Ok(())
}

pub(crate) fn branch_base_journal(conn: &Connection, rev: &str) -> Result<Option<Vec<u8>>, StoreError> {
    use rusqlite::OptionalExtension;
    if !table_exists(conn, "branch_bases")? {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT journal FROM branch_bases WHERE rev = ?1", [rev], |row| row.get(0))
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, kind: &str, props: &[(&str, &str)]) -> EntityRow {
        EntityRow {
            name: name.into(),
            kind: kind.into(),
            props: props.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        }
    }

    fn rows(entries: &[(&str, EntityRow)]) -> Rows {
        entries.iter().map(|(key, e)| (key.to_string(), e.clone())).collect()
    }

    #[test]
    fn identical_snapshots_do_not_differ() {
        let a = rows(&[("1", row("W1", "Wall", &[("h", "3.0")])), ("2", row("L1", "Level", &[]))]);
        assert!(diff_rows(&a, &a).is_empty());
        assert!(diff_rows(&Rows::new(), &Rows::new()).is_empty());
    }

    #[test]
    fn added_removed_and_changed_are_sorted_by_name() {
        let a = rows(&[
            ("1", row("zed", "Wall", &[("h", "3.0"), ("gone", "1.0"), ("same", "1.0")])),
            ("2", row("alpha", "Wall", &[("h", "1.0")])),
            ("3", row("removed-b", "Wall", &[])),
            ("4", row("removed-a", "Wall", &[])),
        ]);
        let b = rows(&[
            ("1", row("zed", "Wall", &[("h", "3.5"), ("new", "x"), ("same", "1.0")])),
            ("2", row("alpha", "Wall", &[("h", "2.0")])),
            ("5", row("added-b", "Wall", &[])),
            ("6", row("added-a", "Wall", &[])),
        ]);
        let d = diff_rows(&a, &b);
        assert_eq!(d.added, ["added-a", "added-b"]);
        assert_eq!(d.removed, ["removed-a", "removed-b"]);
        assert_eq!(
            d.changed,
            [
                ("alpha".to_string(), vec!["h".to_string()]),
                ("zed".to_string(), vec!["gone".to_string(), "h".to_string(), "new".to_string()]),
            ]
        );
        assert!(!d.is_empty());
        let back = diff_rows(&b, &a);
        assert_eq!((back.added.clone(), back.removed.clone()), (d.removed.clone(), d.added.clone()));
    }

    #[test]
    fn a_changed_kind_is_reported_as_the_reserved_key() {
        let a = rows(&[("1", row("w", "Wall", &[("h", "1.0")]))]);
        let b = rows(&[("1", row("w", "Slab", &[("h", "1.0")]))]);
        assert_eq!(diff_rows(&a, &b).changed, [("w".to_string(), vec![KIND_KEY.to_string()])]);
    }

    #[test]
    fn entities_are_matched_by_id_not_by_name() {
        let a = rows(&[("1", row("w", "Wall", &[]))]);
        let b = rows(&[("2", row("w", "Wall", &[]))]);
        let d = diff_rows(&a, &b);
        assert_eq!((d.added, d.removed), (vec!["w".to_string()], vec!["w".to_string()]));
    }

    #[test]
    fn branch_name_validation() {
        for ok in ["main", "arch", "struct", "feat/roof", "rel-1.0", "a_b/c.d"] {
            assert!(is_valid_branch_name(ok), "should be valid: {ok}");
        }
        for bad in ["", " ", "a b", "/arch", "arch/", ".hidden", "arch.", "-bad", "a..b", "a//b", "héllo"] {
            assert!(!is_valid_branch_name(bad), "should be invalid: {bad:?}");
        }
        let long = "a".repeat(129);
        assert!(!is_valid_branch_name(&long));
    }

    #[test]
    fn branch_refs_and_journals_persist_lazily() {
        let dir = std::env::temp_dir().join(format!("bim-store-branch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = crate::Store::open_or_create(&dir).unwrap();
        // Lazy default: no branches table written yet, active_branch defaults to "main".
        assert_eq!(store.active_branch().unwrap(), "main");
        assert!(store.branches().unwrap().is_empty());
        assert!(store.branch_journal("main").unwrap().is_none());

        store.create_branch("main", "0000000000000001").unwrap();
        store.create_branch("struct", "0000000000000001").unwrap();
        store.create_branch("arch", "0000000000000001").unwrap();
        assert!(matches!(store.create_branch("arch", "0000000000000001"), Err(StoreError::BranchExists(_))));
        assert!(matches!(store.create_branch("bad name", "0000000000000001"), Err(StoreError::InvalidBranch(_))));
        assert!(matches!(store.set_active_branch("missing"), Err(StoreError::UnknownBranch(_))));

        let names: Vec<_> = store.branches().unwrap().into_iter().map(|b| b.name).collect();
        assert_eq!(names, ["arch", "main", "struct"]);

        let txn = store.transaction().unwrap();
        txn.save_branch_base("0000000000000001", b"create L1 Level\n").unwrap();
        txn.update_branch_state("arch", "0000000000000002", 2, b"create L1 Level\ncreate W1 Wall\n").unwrap();
        txn.set_active_branch("arch").unwrap();
        txn.commit().unwrap();

        drop(store);
        let reopened = crate::Store::open_existing(&dir).unwrap().unwrap();
        assert_eq!(reopened.active_branch().unwrap(), "arch");
        assert_eq!(reopened.branch("arch").unwrap().unwrap().head_rev, "0000000000000002");
        assert_eq!(reopened.branch("arch").unwrap().unwrap().oplog_len, 2);
        assert_eq!(reopened.branch_journal("arch").unwrap().unwrap(), b"create L1 Level\ncreate W1 Wall\n");
        assert_eq!(reopened.branch_base_journal("0000000000000001").unwrap().unwrap(), b"create L1 Level\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
