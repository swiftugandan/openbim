//! `bim-incr`: demand-driven incremental computation in the style of salsa / rustc's query system.
//!
//! A [`Db`] holds **inputs** (set from outside, each change starting a new *revision*) and
//! memoizes **derived queries** (pure functions of inputs and other queries). While a query
//! executes, every input and query it reads is recorded as a dependency on the executing thread's
//! call stack. When a query is demanded again at a later revision it is **validated red-green**:
//! its recorded dependencies are visited in order, derived ones are validated (and, if need be,
//! re-executed) first, and only when one of them changed after the query was last verified is the
//! query itself re-executed. A re-executed query whose new value equals the old one keeps its old
//! "changed at" revision (**early cutoff**), so nothing that depends on it is dirtied. Setting an
//! input to a value equal to its current one changes nothing at all.
//!
//! Queries and inputs are ordinary types implementing [`Query`] or [`Input`]; keys and values are
//! stored type-erased in one node table, values are returned behind [`Arc`]. The database keeps a
//! log of every query execution ([`Db::take_log`], returned deterministically sorted) so a caller
//! can report exactly what was recomputed.
//!
//! The database is thread-safe (`Db: Send + Sync`): memo reads take a shared `RwLock` read guard,
//! locks are always released before recursive [`Query::execute`] calls, active dependency stacks
//! are thread-local (zero cross-thread dependency bleeding), and concurrent requests for the same
//! uncomputed node coordinate via an in-flight table and [`Condvar`] with same-thread and
//! cross-thread cycle detection. Parallel batch validation ([`Db::ensure_dirty_par`]) uses `rayon`
//! behind the `parallel` Cargo feature and falls back to identical sequential iteration otherwise.

#![forbid(unsafe_code)]

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::ThreadId;

/// Minimum batch size before [`Db::ensure_dirty_par`] dispatches onto `rayon`.
#[cfg(feature = "parallel")]
const PAR_THRESHOLD: usize = 64;

/// Linear-scan cutoff before dependency tracking promotes to a hash set.
const SMALL_SET_CAP: usize = 24;

/// Monotonic database id used to isolate thread-local dependency frames when multiple [`Db`]
/// instances coexist on the same thread.
static NEXT_DB_ID: AtomicU64 = AtomicU64::new(1);

/// Fast non-cryptographic hasher for internal memoization tables (`TypeId`, `NodeId`, `EntityId`,
/// `ThreadId`), eliminating SipHash overhead on hot `db.input` / `db.get` paths.
#[derive(Default)]
struct FxHasher(u64);

impl FxHasher {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    #[inline]
    fn add_word(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(Self::K);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let w = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
            self.add_word(w);
            bytes = &bytes[8..];
        }
        if bytes.len() >= 4 {
            let w = u32::from_ne_bytes(bytes[..4].try_into().unwrap()) as u64;
            self.add_word(w);
            bytes = &bytes[4..];
        }
        if bytes.len() >= 2 {
            let w = u16::from_ne_bytes(bytes[..2].try_into().unwrap()) as u64;
            self.add_word(w);
            bytes = &bytes[2..];
        }
        if let Some(&b) = bytes.first() {
            self.add_word(b as u64);
        }
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add_word(i);
    }

    #[inline]
    fn write_u128(&mut self, i: u128) {
        self.add_word(i as u64);
        self.add_word((i >> 64) as u64);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add_word(i as u64);
    }
}

type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
type FxSet<T> = HashSet<T, BuildHasherDefault<FxHasher>>;

/// Compact reverse-dependency set: avoids heap `HashSet` allocations for the common case of
/// nodes with few dependents.
enum Dependents {
    Small(Vec<NodeId>),
    Large(FxSet<NodeId>),
}

impl Default for Dependents {
    fn default() -> Self {
        Dependents::Small(Vec::new())
    }
}

impl Dependents {
    #[inline]
    fn is_empty(&self) -> bool {
        match self {
            Dependents::Small(v) => v.is_empty(),
            Dependents::Large(s) => s.is_empty(),
        }
    }

    #[inline]
    fn insert(&mut self, id: NodeId) {
        match self {
            Dependents::Small(v) => {
                if !v.contains(&id) {
                    if v.len() >= SMALL_SET_CAP {
                        let mut set: FxSet<NodeId> = FxSet::with_capacity_and_hasher(v.len() * 2, Default::default());
                        set.extend(v.drain(..));
                        set.insert(id);
                        *self = Dependents::Large(set);
                    } else {
                        v.push(id);
                    }
                }
            }
            Dependents::Large(s) => {
                s.insert(id);
            }
        }
    }

    #[inline]
    fn remove(&mut self, id: NodeId) {
        match self {
            Dependents::Small(v) => {
                if let Some(pos) = v.iter().position(|&x| x == id) {
                    v.swap_remove(pos);
                }
            }
            Dependents::Large(s) => {
                s.remove(&id);
            }
        }
    }

    #[inline]
    fn extend_into(&self, dst: &mut Vec<NodeId>) {
        match self {
            Dependents::Small(v) => dst.extend_from_slice(v),
            Dependents::Large(s) => dst.extend(s.iter().copied()),
        }
    }
}

/// An input of the database: a family of cells keyed by `Key`, each holding a `Value` or nothing.
pub trait Input: 'static {
    /// Which cell of the input family.
    type Key: Clone + Eq + Hash + Send + Sync + 'static;
    /// The cell's value; a set to an equal value does not start a new revision.
    type Value: PartialEq + Send + Sync + 'static;
}

/// A derived query: a pure function of the inputs and queries it reads through the [`Db`].
pub trait Query: 'static {
    /// Which instance of the query family.
    type Key: Clone + Eq + Hash + Ord + fmt::Debug + Send + Sync + 'static;
    /// The result; compared with the previous one for early cutoff.
    type Value: PartialEq + Send + Sync + 'static;
    /// Computes the value, reading inputs with [`Db::input`] and other queries with [`Db::get`]
    /// (every read is recorded as a dependency). Must not set inputs.
    fn execute(db: &Db, key: &Self::Key) -> Self::Value;
}

/// A revision counter: every effective input change increments it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Revision(pub u64);

/// One query execution, from the database's log.
#[derive(Clone)]
pub struct Executed {
    query: TypeId,
    name: &'static str,
    key: Arc<dyn Any + Send + Sync>,
    handle: Arc<dyn DynQuery>,
}

impl Executed {
    /// Whether this execution was of query `Q`.
    pub fn is<Q: Query>(&self) -> bool {
        self.query == TypeId::of::<Q>()
    }

    /// The key of the execution if it was of query `Q`.
    pub fn key<Q: Query>(&self) -> Option<&Q::Key> {
        if self.is::<Q>() {
            self.key.downcast_ref::<Q::Key>()
        } else {
            None
        }
    }

    /// The query's type name (for diagnostics).
    pub fn query_name(&self) -> &'static str {
        self.name
    }
}

impl fmt::Debug for Executed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Executed({})", self.name)
    }
}

type NodeId = usize;

/// Re-validates a derived node without knowing its query type at the call site.
trait DynQuery: Send + Sync {
    fn ensure(&self, db: &Db);
    fn executed(&self, handle: Arc<dyn DynQuery>) -> Executed;
    fn key_any(&self) -> &dyn Any;
    fn key_debug(&self) -> String;
    fn cmp_same(&self, other: &dyn Any) -> Ordering;
}

struct Handle<Q: Query> {
    key: Q::Key,
}

impl<Q: Query> DynQuery for Handle<Q> {
    fn ensure(&self, db: &Db) {
        db.ensure::<Q>(&self.key);
    }
    fn executed(&self, handle: Arc<dyn DynQuery>) -> Executed {
        Executed {
            query: TypeId::of::<Q>(),
            name: std::any::type_name::<Q>(),
            key: Arc::new(self.key.clone()),
            handle,
        }
    }
    fn key_any(&self) -> &dyn Any {
        &self.key
    }
    fn key_debug(&self) -> String {
        format!("{:?}", self.key)
    }
    fn cmp_same(&self, other: &dyn Any) -> Ordering {
        match other.downcast_ref::<Q::Key>() {
            Some(o) => self.key.cmp(o),
            None => Ordering::Equal,
        }
    }
}

enum Kind {
    Input,
    Derived(Arc<dyn DynQuery>),
}

struct Node {
    kind: Kind,
    query_type: Option<TypeId>,
    /// The revision at which the value last changed (0: never had a value).
    changed_at: u64,
    /// The revision at which the value was last known to be up to date.
    verified_at: u64,
    /// Whether an ancestor input changed since this derived node was last verified.
    maybe_dirty: bool,
    /// Recorded dependencies of the last execution, in read order (derived nodes only).
    deps: Vec<NodeId>,
    /// Derived nodes whose `deps` currently contain this node (empty for leaves, zero alloc).
    dependents: Dependents,
    /// The value (`None` for an input that was never set or was set to nothing, and for a
    /// derived node that never executed).
    value: Option<Arc<dyn Any + Send + Sync>>,
}

#[derive(Default)]
struct Frame {
    deps: Vec<NodeId>,
    seen: Option<FxSet<NodeId>>,
}

impl Frame {
    #[inline]
    fn record(&mut self, id: NodeId) {
        if let Some(set) = self.seen.as_mut() {
            if set.insert(id) {
                self.deps.push(id);
            }
            return;
        }
        if !self.deps.contains(&id) {
            if self.deps.len() >= SMALL_SET_CAP {
                let mut set: FxSet<NodeId> = FxSet::with_capacity_and_hasher(self.deps.len() * 2, Default::default());
                set.extend(self.deps.iter().copied());
                set.insert(id);
                self.seen = Some(set);
            }
            self.deps.push(id);
        }
    }

    #[inline]
    fn contains(&self, id: NodeId) -> bool {
        match &self.seen {
            Some(set) => set.contains(&id),
            None => self.deps.contains(&id),
        }
    }
}

thread_local! {
    /// Per-thread stack of executing queries, keyed by owning `Db::db_id`.
    static ACTIVE_FRAMES: RefCell<Vec<(u64, Frame)>> = const { RefCell::new(Vec::new()) };
}

/// Pops the pushed dependency frame on drop so panics never corrupt the thread-local stack.
struct FrameGuard {
    db_id: u64,
    active: bool,
}

impl FrameGuard {
    #[inline]
    fn push(db_id: u64) -> Self {
        ACTIVE_FRAMES.with(|stack| {
            stack.borrow_mut().push((db_id, Frame::default()));
        });
        Self { db_id, active: true }
    }

    #[inline]
    fn finish(mut self) -> Frame {
        self.active = false;
        ACTIVE_FRAMES.with(|stack| {
            let (id, frame) = stack.borrow_mut().pop().expect("frame pushed before execution");
            debug_assert_eq!(id, self.db_id);
            frame
        })
    }
}

impl Drop for FrameGuard {
    fn drop(&mut self) {
        if self.active {
            ACTIVE_FRAMES.with(|stack| {
                let mut s = stack.borrow_mut();
                if let Some((id, _)) = s.last() {
                    if *id == self.db_id {
                        s.pop();
                    }
                }
            });
        }
    }
}

const CHUNK_BITS: usize = 12;
const CHUNK_SIZE: usize = 1 << CHUNK_BITS;
const CHUNK_MASK: usize = CHUNK_SIZE - 1;

/// Fixed-chunk segmented storage for [`Node`]s so growth allocates only one `4096`-node chunk
/// instead of reallocating and copying the entire node table under the write lock.
#[derive(Default)]
struct NodeStore {
    chunks: Vec<Vec<Node>>,
    len: usize,
}

impl NodeStore {
    #[inline]
    fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn get(&self, id: NodeId) -> Option<&Node> {
        self.chunks
            .get(id >> CHUNK_BITS)
            .and_then(|c| c.get(id & CHUNK_MASK))
    }

    #[inline]
    fn push(&mut self, node: Node) -> NodeId {
        let id = self.len;
        let ci = id >> CHUNK_BITS;
        if ci == self.chunks.len() {
            self.chunks.push(Vec::with_capacity(CHUNK_SIZE));
        }
        self.chunks[ci].push(node);
        self.len += 1;
        id
    }
}

impl std::ops::Index<NodeId> for NodeStore {
    type Output = Node;

    #[inline]
    fn index(&self, id: NodeId) -> &Self::Output {
        &self.chunks[id >> CHUNK_BITS][id & CHUNK_MASK]
    }
}

impl std::ops::IndexMut<NodeId> for NodeStore {
    #[inline]
    fn index_mut(&mut self, id: NodeId) -> &mut Self::Output {
        &mut self.chunks[id >> CHUNK_BITS][id & CHUNK_MASK]
    }
}

#[derive(Default)]
struct Inner {
    revision: u64,
    /// Per input or query type: its key → node table (`FxMap<K, NodeId>`).
    tables: FxMap<TypeId, Box<dyn Any + Send + Sync>>,
    nodes: NodeStore,
    dirty_by_type: FxMap<TypeId, Vec<NodeId>>,
    log: Vec<Executed>,
}

#[derive(Default)]
struct WaitState {
    /// Nodes currently being validated or executed, mapped to `(owner_thread, query_name)`.
    in_flight: FxMap<NodeId, (ThreadId, &'static str)>,
    /// Threads currently blocked waiting for a node in `in_flight`.
    waiting_on: FxMap<ThreadId, NodeId>,
    /// Number of threads currently blocked on `cvar` (skips `notify_all` syscalls when 0).
    waiters: usize,
}

enum Claim<'a> {
    Owned(ClaimGuard<'a>),
    Waited,
}

/// Releases an in-flight node claim and wakes waiting threads (even if execution panics).
struct ClaimGuard<'a> {
    db: &'a Db,
    id: NodeId,
}

impl Drop for ClaimGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        let mut ws = self.db.wait_state.lock().unwrap_or_else(|e| e.into_inner());
        ws.in_flight.remove(&self.id);
        let wake = ws.waiters > 0;
        drop(ws);
        if wake {
            self.db.cvar.notify_all();
        }
    }
}

/// The incremental database: inputs, memoized queries, the dependency graph and the execution log.
///
/// `Db` is `Send + Sync`; locks are never held across [`Query::execute`] calls or recursive
/// validations.
pub struct Db {
    db_id: u64,
    inner: RwLock<Inner>,
    wait_state: Mutex<WaitState>,
    cvar: Condvar,
}

impl Default for Db {
    fn default() -> Self {
        Db::new()
    }
}

impl Db {
    /// An empty database at revision 0.
    pub fn new() -> Db {
        Db {
            db_id: NEXT_DB_ID.fetch_add(1, AtomicOrdering::Relaxed),
            inner: RwLock::new(Inner::default()),
            wait_state: Mutex::new(WaitState::default()),
            cvar: Condvar::new(),
        }
    }

    /// The current revision.
    pub fn revision(&self) -> Revision {
        Revision(self.inner.read().unwrap_or_else(|e| e.into_inner()).revision)
    }

    /// The node of `key` in the table of type `T` (an input or a query type), created with
    /// `make` when absent.
    fn node_of<T: 'static, K: Clone + Eq + Hash + Send + Sync + 'static>(
        &self,
        key: &K,
        query_type: Option<TypeId>,
        make: impl FnOnce() -> Kind,
    ) -> NodeId {
        if let Some(id) = {
            let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
            inner
                .tables
                .get(&TypeId::of::<T>())
                .and_then(|t| t.downcast_ref::<FxMap<K, NodeId>>())
                .and_then(|t| t.get(key))
                .copied()
        } {
            return id;
        }
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if let Some(&id) = inner
            .tables
            .get(&TypeId::of::<T>())
            .and_then(|t| t.downcast_ref::<FxMap<K, NodeId>>())
            .and_then(|t| t.get(key))
        {
            return id;
        }
        let id = inner.nodes.len();
        let table = inner
            .tables
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(FxMap::<K, NodeId>::default()))
            .downcast_mut::<FxMap<K, NodeId>>()
            .expect("one key type per table");
        table.insert(key.clone(), id);
        let pushed = inner.nodes.push(Node {
            kind: make(),
            query_type,
            changed_at: 0,
            verified_at: 0,
            maybe_dirty: query_type.is_some(),
            deps: Vec::new(),
            dependents: Dependents::default(),
            value: None,
        });
        debug_assert_eq!(pushed, id);
        id
    }

    /// Claims exclusive evaluation rights for `id`, panicking on same-thread or cross-thread
    /// cycles, or blocking until the current owner finishes.
    #[inline]
    fn claim_node(&self, id: NodeId, name: &'static str) -> Claim<'_> {
        let me = std::thread::current().id();
        let mut ws = self.wait_state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(owner, _)) = ws.in_flight.get(&id) {
            if owner == me {
                drop(ws);
                panic!("bim-incr: query cycle: {name} demands itself");
            }
            // Detect cross-thread cycles via the wait-for graph before blocking.
            let mut cur = owner;
            let limit = ws.waiting_on.len() + 1;
            for _ in 0..limit {
                let Some(&next_node) = ws.waiting_on.get(&cur) else { break };
                let Some(&(next_owner, _)) = ws.in_flight.get(&next_node) else { break };
                if next_owner == me {
                    drop(ws);
                    panic!("bim-incr: query cycle: {name} demands itself");
                }
                cur = next_owner;
            }
            ws.waiting_on.insert(me, id);
            ws.waiters += 1;
            ws = self.cvar.wait(ws).unwrap_or_else(|e| e.into_inner());
            ws.waiters = ws.waiters.saturating_sub(1);
            ws.waiting_on.remove(&me);
            return Claim::Waited;
        }
        ws.in_flight.insert(id, (me, name));
        Claim::Owned(ClaimGuard { db: self, id })
    }

    /// Sets input cell `key` to `value` (`None` clears it). Starts a new revision only when the
    /// value differs from the current one.
    pub fn set<I: Input>(&self, key: &I::Key, value: Option<I::Value>) {
        let id = self.node_of::<I, I::Key>(key, None, || Kind::Input);
        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let same = match (&inner.nodes[id].value, &value) {
            (None, None) => true,
            (Some(old), Some(new)) => old.downcast_ref::<I::Value>().map_or(false, |old| old == new),
            _ => false,
        };
        if same {
            return;
        }
        inner.revision += 1;
        let rev = inner.revision;
        let node = &mut inner.nodes[id];
        node.value = value.map(|v| Arc::new(v) as Arc<dyn Any + Send + Sync>);
        node.changed_at = rev;
        node.verified_at = rev;
        mark_dependents_dirty(&mut inner, id);
    }

    /// Reads input cell `key`, recording the dependency of the executing query (if any). `None`
    /// when the cell was never set or was cleared.
    pub fn input<I: Input>(&self, key: &I::Key) -> Option<Arc<I::Value>> {
        // Fast path: lookup node id and clone value under a single shared read lock.
        let hit = {
            let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
            inner
                .tables
                .get(&TypeId::of::<I>())
                .and_then(|t| t.downcast_ref::<FxMap<I::Key, NodeId>>())
                .and_then(|t| t.get(key))
                .map(|&id| {
                    let val = inner.nodes[id]
                        .value
                        .clone()
                        .and_then(|v| Arc::downcast::<I::Value>(v).ok());
                    (id, val)
                })
        };
        let (id, value) = match hit {
            Some(pair) => pair,
            None => {
                let id = self.node_of::<I, I::Key>(key, None, || Kind::Input);
                let val = {
                    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
                    inner.nodes[id]
                        .value
                        .clone()
                        .and_then(|v| Arc::downcast::<I::Value>(v).ok())
                };
                (id, val)
            }
        };
        record(self.db_id, id);
        value
    }

    /// The value of query `Q` at `key`, memoized; executes it only when it has never run or one
    /// of its dependencies changed since. Records the dependency of the executing query (if any).
    pub fn get<Q: Query>(&self, key: &Q::Key) -> Arc<Q::Value> {
        let (id, value) = self.ensure::<Q>(key);
        record(self.db_id, id);
        value
    }

    /// Collects dirty node handles for query `Q` matching `filter` (without holding database locks
    /// while invoking `filter`).
    fn collect_dirty<Q: Query>(&self, mut filter: impl FnMut(&Q::Key) -> bool) -> Vec<Arc<dyn DynQuery>> {
        let dirty = {
            let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
            inner.dirty_by_type.remove(&TypeId::of::<Q>()).unwrap_or_default()
        };
        if dirty.is_empty() {
            return Vec::new();
        }
        let candidates: Vec<Arc<dyn DynQuery>> = {
            let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
            dirty
                .into_iter()
                .filter_map(|nid| {
                    let node = inner.nodes.get(nid)?;
                    if !node.maybe_dirty {
                        return None;
                    }
                    match &node.kind {
                        Kind::Derived(h) => Some(Arc::clone(h)),
                        Kind::Input => None,
                    }
                })
                .collect()
        };
        candidates
            .into_iter()
            .filter(|h| h.key_any().downcast_ref::<Q::Key>().is_some_and(&mut filter))
            .collect()
    }

    /// Re-validates every memoized node of query `Q` that may be dirty and whose key passes
    /// `filter`, without touching unaffected nodes.
    pub fn ensure_dirty<Q: Query>(&self, filter: impl FnMut(&Q::Key) -> bool) {
        for handle in self.collect_dirty::<Q>(filter) {
            handle.ensure(self);
        }
    }

    /// Like [`Db::ensure_dirty`], validating dirty nodes in parallel via `rayon` when compiled
    /// with the `parallel` feature and the batch is large enough to amortize scheduling overhead.
    pub fn ensure_dirty_par<Q: Query>(&self, filter: impl Fn(&Q::Key) -> bool + Sync) {
        let handles = self.collect_dirty::<Q>(filter);
        #[cfg(feature = "parallel")]
        if handles.len() >= PAR_THRESHOLD {
            use rayon::prelude::*;
            handles.par_iter().for_each(|h| h.ensure(self));
            return;
        }
        for handle in handles {
            handle.ensure(self);
        }
    }

    /// Brings the node of `Q`/`key` up to date without recording a dependency on it.
    fn ensure<Q: Query>(&self, key: &Q::Key) -> (NodeId, Arc<Q::Value>) {
        // Fast path: lookup and return fresh value under a single shared read lock.
        let found = {
            let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
            inner
                .tables
                .get(&TypeId::of::<Q>())
                .and_then(|t| t.downcast_ref::<FxMap<Q::Key, NodeId>>())
                .and_then(|t| t.get(key))
                .map(|&id| {
                    let node = &inner.nodes[id];
                    let val = if !node.maybe_dirty { node.value.clone() } else { None };
                    (id, val)
                })
        };
        let id = match found {
            Some((id, Some(value))) => {
                return (id, Arc::downcast::<Q::Value>(value).expect("one value type per query"));
            }
            Some((id, None)) => id,
            None => self.node_of::<Q, Q::Key>(key, Some(TypeId::of::<Q>()), || {
                Kind::Derived(Arc::new(Handle::<Q> { key: key.clone() }))
            }),
        };

        loop {
            let Claim::Owned(_claim) = self.claim_node(id, std::any::type_name::<Q>()) else {
                // Re-check freshness after waiting on another thread.
                if let Some(value) = {
                    let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
                    let node = &inner.nodes[id];
                    if !node.maybe_dirty { node.value.clone() } else { None }
                } {
                    return (id, Arc::downcast::<Q::Value>(value).expect("one value type per query"));
                }
                continue;
            };

            let (has_value, verified_at, start_rev, deps, cached_val) = {
                let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
                let node = &inner.nodes[id];
                if !node.maybe_dirty {
                    if let Some(value) = node.value.clone() {
                        return (id, Arc::downcast::<Q::Value>(value).expect("one value type per query"));
                    }
                }
                (node.value.is_some(), node.verified_at, inner.revision, node.deps.clone(), node.value.clone())
            };

            let mut dirty = !has_value;
            if !dirty {
                for d in deps {
                    self.ensure_node(d);
                    let changed = self.inner.read().unwrap_or_else(|e| e.into_inner()).nodes[d].changed_at;
                    if changed > verified_at {
                        dirty = true;
                        break;
                    }
                }
            }
            if dirty {
                let value = self.execute::<Q>(id, key, start_rev);
                return (id, value);
            } else {
                let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
                let rev = inner.revision;
                let node = &mut inner.nodes[id];
                if rev == start_rev {
                    node.verified_at = rev;
                    node.maybe_dirty = false;
                }
            }

            let value = cached_val.expect("validated clean query has a value");
            return (id, Arc::downcast::<Q::Value>(value).expect("one value type per query"));
        }
    }

    /// Brings any node up to date (inputs are always up to date).
    fn ensure_node(&self, id: NodeId) {
        let handle = {
            let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
            let node = &inner.nodes[id];
            if !node.maybe_dirty && node.value.is_some() {
                return;
            }
            match &node.kind {
                Kind::Input => return,
                Kind::Derived(h) => Arc::clone(h),
            }
        };
        handle.ensure(self);
    }

    fn execute<Q: Query>(&self, id: NodeId, key: &Q::Key, start_rev: u64) -> Arc<Q::Value> {
        let frame_guard = FrameGuard::push(self.db_id);
        let value = Q::execute(self, key);
        let frame = frame_guard.finish();
        let value_arc = Arc::new(value);
        let value_any: Arc<dyn Any + Send + Sync> = Arc::clone(&value_arc) as Arc<dyn Any + Send + Sync>;

        let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let rev = inner.revision;
        let old_deps = std::mem::take(&mut inner.nodes[id].deps);
        if old_deps.is_empty() {
            for &d in &frame.deps {
                inner.nodes[d].dependents.insert(id);
            }
        } else if old_deps != frame.deps {
            if old_deps.len() <= SMALL_SET_CAP {
                for &d in &old_deps {
                    if !frame.contains(d) {
                        inner.nodes[d].dependents.remove(id);
                    }
                }
                for &d in &frame.deps {
                    if !old_deps.contains(&d) {
                        inner.nodes[d].dependents.insert(id);
                    }
                }
            } else {
                let old_set: FxSet<NodeId> = old_deps.iter().copied().collect();
                for &d in &old_deps {
                    if !frame.contains(d) {
                        inner.nodes[d].dependents.remove(id);
                    }
                }
                for &d in &frame.deps {
                    if !old_set.contains(&d) {
                        inner.nodes[d].dependents.insert(id);
                    }
                }
            }
        }
        let qt = TypeId::of::<Q>();
        let node = &mut inner.nodes[id];
        let unchanged = node
            .value
            .as_ref()
            .and_then(|old| old.downcast_ref::<Q::Value>())
            .map_or(false, |old| *old == *value_arc);
        if !unchanged {
            node.changed_at = start_rev;
        }
        node.verified_at = start_rev;
        let stale_rev = rev != start_rev;
        node.maybe_dirty = stale_rev;
        node.value = Some(value_any);
        node.deps = frame.deps;
        let executed = match &node.kind {
            Kind::Derived(h) => h.executed(Arc::clone(h)),
            Kind::Input => unreachable!("inputs are not executed"),
        };
        if stale_rev {
            inner.dirty_by_type.entry(qt).or_default().push(id);
        }
        inner.log.push(executed);
        value_arc
    }

    /// Current number of entries in the execution log.
    pub fn log_len(&self) -> usize {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).log.len()
    }

    /// Visits execution log entries starting at `start` without draining the log.
    pub fn visit_log_from(&self, start: usize, mut f: impl FnMut(&Executed)) {
        let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if start < inner.log.len() {
            for entry in &inner.log[start..] {
                f(entry);
            }
        }
    }

    /// Takes the log of every query execution since the last call, deterministically sorted by
    /// query type name and key order.
    pub fn take_log(&self) -> Vec<Executed> {
        let mut log = {
            let mut inner = self.inner.write().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut inner.log)
        };
        log.sort_by(|a, b| {
            a.name.cmp(b.name).then_with(|| {
                if a.query == b.query {
                    a.handle.cmp_same(b.handle.key_any())
                } else {
                    a.handle.key_debug().cmp(&b.handle.key_debug())
                }
            })
        });
        log
    }

    /// Whether query `Q` at `key` holds a memoized value (fresh or not).
    pub fn is_memoized<Q: Query>(&self, key: &Q::Key) -> bool {
        let inner = self.inner.read().unwrap_or_else(|e| e.into_inner());
        inner
            .tables
            .get(&TypeId::of::<Q>())
            .and_then(|t| t.downcast_ref::<FxMap<Q::Key, NodeId>>())
            .and_then(|t| t.get(key))
            .map_or(false, |&id| inner.nodes[id].value.is_some())
    }

    /// The names of the queries currently executing (for diagnostics), sorted for determinism.
    pub fn executing(&self) -> Vec<&'static str> {
        let ws = self.wait_state.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<&'static str> = ws.in_flight.values().map(|&(_, name)| name).collect();
        out.sort_unstable();
        out
    }
}

/// Records `id` as a dependency of the innermost executing query on this thread for `db_id`.
#[inline]
fn record(db_id: u64, id: NodeId) {
    ACTIVE_FRAMES.with(|stack| {
        if let Some((top_db, frame)) = stack.borrow_mut().last_mut() {
            if *top_db == db_id {
                frame.record(id);
            }
        }
    });
}

/// Marks every derived node transitively reachable from `root` as potentially dirty.
fn mark_dependents_dirty(inner: &mut Inner, root: NodeId) {
    if inner.nodes[root].dependents.is_empty() {
        return;
    }
    let mut stack: Vec<NodeId> = Vec::new();
    inner.nodes[root].dependents.extend_into(&mut stack);
    let mut next_buf: Vec<NodeId> = Vec::new();
    while let Some(nid) = stack.pop() {
        let qt = {
            let node = &mut inner.nodes[nid];
            if node.maybe_dirty {
                continue;
            }
            let Some(qt) = node.query_type else {
                continue;
            };
            node.maybe_dirty = true;
            next_buf.clear();
            node.dependents.extend_into(&mut next_buf);
            qt
        };
        inner.dirty_by_type.entry(qt).or_default().push(nid);
        stack.extend_from_slice(&next_buf);
    }
}

#[cfg(test)]
mod tests;
