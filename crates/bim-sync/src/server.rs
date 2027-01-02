//! Async `BIMS` server over `tokio` + `tungstenite` + optional `rustls` TLS (`wss://`).
//!
//! **Concurrency.** Each accepted connection runs as a lightweight `tokio` task bounded by a
//! [`Semaphore`] of [`MAX_CONNECTIONS`]. The [`Backend`] sits behind a mutex accessed exclusively
//! via `tokio::task::spawn_blocking`, never across `.await` points.
//!
//! **Security & RBAC.** When [`ServerConfig::auth`] is set, the first `Hello` frame must supply a
//! valid token authorized for the requested branch. Failures emit `AuthError { code: 401|403,
//! message }` and close immediately before any `Delta`, `CheckpointReset`, `CatalogManifest`, or
//! `OpsBroadcast` is sent. Every `Push` batch is checked atomically against the principal's role
//! and discipline ACL inside the same backend lock as `merge`.
//!
//! **Compaction horizon `VV_c`.** When the server holds a signed checkpoint at `VV_c` and a peer's
//! `VV` does not dominate `VV_c` (or its known horizon differs), the server emits
//! `CheckpointReset { snapshot, ops }` instead of `Delta` so offline peers cannot resurrect
//! compacted tombstones.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::io::{self, Write};
use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use bim_doc::EntityId;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Semaphore};

use crate::auth::{AuthConfig, Principal};
use crate::checkpoint::Checkpoint;
use crate::error::SyncError;
use crate::log::{vv_dominates, vv_max, OpLog, VersionVector};
use crate::net::{self, AsyncSocket, Limits};
use crate::op::StampedOp;
use crate::proto::{self, BranchInfo, CatalogEntry, Message, PresenceEntry, SessionMode};

/// Most connections served at once.
pub const MAX_CONNECTIONS: usize = 256;

/// How long a failing `accept` is retried before the server gives up.
const ACCEPT_RETRIES: u32 = 200;

/// Server runtime configuration: timeouts, optional TLS (`wss://`), and optional auth/RBAC config.
#[derive(Clone, Default)]
pub struct ServerConfig {
    /// Per-message and close handshake deadlines.
    pub limits: Limits,
    /// Optional `rustls` TLS server config (`None` serves plain `ws://`).
    pub tls: Option<Arc<rustls::ServerConfig>>,
    /// Optional authentication and discipline-scoped RBAC configuration.
    pub auth: Option<Arc<AuthConfig>>,
}

/// The durable state behind a server.
pub trait Backend: Send + 'static {
    /// The durable log, after catching up any edits made to the server's own copy of the project.
    fn snapshot(&mut self) -> Result<OpLog, String>;
    /// Durably merges `ops` into the log (and into whatever is derived from it) **before it
    /// returns**, and returns the merged log. Merging an edit the log already holds is a no-op;
    /// merging a different edit under a held stamp, or an invalid edit, is an error that changes
    /// nothing.
    fn merge(&mut self, ops: Vec<StampedOp>) -> Result<OpLog, String>;
    /// Project catalogues available under `<dir>/catalogs/` as `(name, raw_json_bytes)` pairs,
    /// sorted by `name`. Defaults to empty for in-memory test backends.
    fn catalogs(&mut self) -> Result<Vec<(String, Vec<u8>)>, String> {
        Ok(Vec::new())
    }
    /// Signed compaction checkpoint recording horizon `VV_c`, if the project has been compacted.
    fn checkpoint(&mut self) -> Result<Option<Checkpoint>, String> {
        Ok(None)
    }
    /// Branch-scoped snapshot. Defaults to [`Backend::snapshot`] for `"main"` and returns an
    /// error for other branches so unbranched backends never leak ops across branches.
    fn snapshot_branch(&mut self, branch: &str) -> Result<OpLog, String> {
        if branch == "main" {
            self.snapshot()
        } else {
            Err(format!("branch `{branch}` is not supported by this backend"))
        }
    }
    /// Durably merges `ops` into `branch`. Defaults to [`Backend::merge`] for `"main"` and
    /// refuses other branches so edits never leak into `"main"`.
    fn merge_branch(&mut self, branch: &str, ops: Vec<StampedOp>) -> Result<OpLog, String> {
        if branch == "main" {
            self.merge(ops)
        } else {
            Err(format!("branch `{branch}` is not supported by this backend"))
        }
    }
    /// Branch-scoped signed compaction checkpoint.
    fn checkpoint_branch(&mut self, branch: &str) -> Result<Option<Checkpoint>, String> {
        if branch == "main" {
            self.checkpoint()
        } else {
            Ok(None)
        }
    }
    /// Known branch refs sorted alphabetically by name.
    fn branches(&mut self) -> Result<Vec<BranchInfo>, String> {
        let log = self.snapshot()?;
        let head_rev = format!("{:016x}", log.materialize().doc.content_hash());
        Ok(vec![BranchInfo {
            name: "main".to_string(),
            head_rev,
            op_count: log.len() as u64,
        }])
    }
}

/// Writes a line to stderr. Never panics, even if stderr is closed.
pub fn log_line(message: &str) {
    let _ = writeln!(io::stderr(), "bim: sync: {message}");
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// In-memory hub for connected `Live` sessions: outbound broadcast queues and connection-scoped
/// ephemeral presence (never persisted to `OpLog` or `doc.oplog`).
struct LivePeer {
    branch: String,
    tx: mpsc::UnboundedSender<Message>,
    presence: Option<PresenceEntry>,
}

#[derive(Default)]
struct Hub {
    peers: HashMap<u64, LivePeer>,
}

impl Hub {
    fn register(&mut self, conn_id: u64, branch: String, tx: mpsc::UnboundedSender<Message>) {
        self.peers.insert(conn_id, LivePeer { branch, tx, presence: None });
    }

    fn unregister(&mut self, conn_id: u64) {
        if let Some(removed) = self.peers.remove(&conn_id) {
            if removed.presence.is_some() {
                self.broadcast_presence(&removed.branch);
            }
        }
    }

    fn set_presence(&mut self, conn_id: u64, entry: Option<PresenceEntry>) {
        let branch = if let Some(peer) = self.peers.get_mut(&conn_id) {
            if peer.presence != entry {
                peer.presence = entry;
                Some(peer.branch.clone())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(branch) = branch {
            self.broadcast_presence(&branch);
        }
    }

    fn presence_list(&self, branch: &str) -> Vec<PresenceEntry> {
        let mut list: Vec<PresenceEntry> = self
            .peers
            .values()
            .filter(|p| p.branch == branch)
            .filter_map(|p| p.presence.clone())
            .collect();
        list.sort_by(|a, b| a.peer.cmp(&b.peer).then_with(|| a.label.cmp(&b.label)));
        list
    }

    fn broadcast_presence(&self, branch: &str) {
        let msg = Message::PresenceUpdate { peers: self.presence_list(branch) };
        for peer in self.peers.values() {
            if peer.branch == branch {
                let _ = peer.tx.send(msg.clone());
            }
        }
    }

    fn broadcast_ops(&self, branch: &str, exclude_conn: Option<u64>, ops: Vec<StampedOp>) {
        if ops.is_empty() {
            return;
        }
        let msg = Message::OpsBroadcast { ops };
        for (&id, peer) in &self.peers {
            if peer.branch == branch && exclude_conn != Some(id) {
                let _ = peer.tx.send(msg.clone());
            }
        }
    }
}

/// Removes a `Live` connection from [`Hub`] (and broadcasts updated presence) on exit or unwind.
struct LiveGuard {
    hub: Arc<Mutex<Hub>>,
    conn_id: u64,
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        lock(&self.hub).unregister(self.conn_id);
    }
}

/// Serves `listener` until it fails for good, running an async `tokio` runtime with default config.
pub fn serve<B: Backend>(listener: StdTcpListener, backend: B) -> io::Error {
    serve_with_config(listener, backend, ServerConfig::default())
}

/// [`serve`] with explicit waiting limits (plain `ws://`, no auth).
pub fn serve_with<B: Backend>(listener: StdTcpListener, backend: B, limits: Limits) -> io::Error {
    serve_with_config(listener, backend, ServerConfig { limits, tls: None, auth: None })
}

/// [`serve`] with explicit [`ServerConfig`] (TLS, auth/RBAC, limits).
pub fn serve_with_config<B: Backend>(listener: StdTcpListener, backend: B, config: ServerConfig) -> io::Error {
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => return e,
    };
    rt.block_on(async move {
        if let Err(e) = listener.set_nonblocking(true) {
            return e;
        }
        let listener = match TcpListener::from_std(listener) {
            Ok(l) => l,
            Err(e) => return e,
        };
        serve_async(listener, backend, config).await
    })
}

/// Async server accept loop using `tokio` tasks (one lightweight task per connection, no OS thread
/// per client).
pub async fn serve_async<B: Backend>(listener: TcpListener, backend: B, config: ServerConfig) -> io::Error {
    let backend = Arc::new(Mutex::new(backend));
    let hub = Arc::new(Mutex::new(Hub::default()));
    let semaphore = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let next_conn_id = AtomicU64::new(1);
    let mut failures = 0u32;
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => {
                failures = 0;
                stream
            }
            Err(e) => {
                failures += 1;
                if failures > ACCEPT_RETRIES {
                    return e;
                }
                log_line(&format!("accept failed: {e}"));
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            }
        };
        let Ok(permit) = Arc::clone(&semaphore).try_acquire_owned() else {
            log_line("too many connections; one was refused");
            continue;
        };
        let conn_id = next_conn_id.fetch_add(1, Ordering::Relaxed);
        let backend = Arc::clone(&backend);
        let hub = Arc::clone(&hub);
        let config = config.clone();
        tokio::spawn(async move {
            let _permit = permit;
            match handle(stream, conn_id, backend, hub, config).await {
                Ok(()) => {}
                Err(e) => log_line(&format!("connection failed: {e}")),
            }
        });
    }
}

async fn handle<B: Backend>(
    stream: TcpStream,
    conn_id: u64,
    backend: Arc<Mutex<B>>,
    hub: Arc<Mutex<Hub>>,
    config: ServerConfig,
) -> Result<(), SyncError> {
    let mut ws = net::accept_ws(stream, config.tls.clone(), config.limits.message).await?;
    let result = converse(&mut ws, conn_id, &backend, &hub, &config).await;
    match &result {
        Ok(()) => {}
        Err(SyncError::Auth { code, message }) => {
            let _ = proto::send_async(
                &mut ws,
                &Message::AuthError { code: *code, message: message.clone() },
                config.limits.close,
            )
            .await;
            proto::close_async(&mut ws, config.limits.close).await;
        }
        Err(e) => {
            let _ = proto::send_async(&mut ws, &Message::Error { message: e.to_string() }, config.limits.close).await;
            proto::close_async(&mut ws, config.limits.close).await;
        }
    }
    result
}

async fn run_blocking<T, F>(f: F) -> Result<T, SyncError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, SyncError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| SyncError::Backend(format!("backend task failed: {e}")))?
}

fn existing_kinds_of(log: &OpLog) -> BTreeMap<EntityId, String> {
    log.materialize().doc.entities().map(|e| (e.id, e.kind.clone())).collect()
}

/// Checks RBAC and merges `pushed` into `branch` atomically under a single backend mutex acquisition.
async fn authorized_merge<B: Backend>(
    backend: &Arc<Mutex<B>>,
    branch: &str,
    principal: Option<Principal>,
    pushed: Vec<StampedOp>,
) -> Result<(OpLog, Vec<StampedOp>), SyncError> {
    let backend = Arc::clone(backend);
    let branch = branch.to_string();
    run_blocking(move || {
        let mut guard = lock(&backend);
        if let Some(ref p) = principal {
            if !pushed.is_empty() {
                let current = guard.snapshot_branch(&branch).map_err(SyncError::Backend)?;
                let existing = existing_kinds_of(&current);
                if let Err((code, message)) = p.authorize_ops(&pushed, &existing) {
                    return Err(SyncError::Auth { code, message });
                }
            }
        }
        let broadcast = pushed.clone();
        let merged = guard.merge_branch(&branch, pushed).map_err(SyncError::Backend)?;
        Ok((merged, broadcast))
    })
    .await
}

async fn converse<B: Backend>(
    ws: &mut AsyncSocket,
    conn_id: u64,
    backend: &Arc<Mutex<B>>,
    hub: &Arc<Mutex<Hub>>,
    config: &ServerConfig,
) -> Result<(), SyncError> {
    let limits = config.limits;
    // A client may connect and leave without a word (a liveness probe): not an error.
    let (token, branch, mode, client, client_horizon) = match proto::recv_async(ws, limits.message).await? {
        None => return Ok(()),
        Some(Message::Hello { token, branch, mode, summary, horizon, .. }) => {
            (token, branch, mode, summary, horizon)
        }
        Some(_) => return Err(SyncError::Protocol("the first message must be Hello".to_string())),
    };

    // Single in-protocol auth handshake BEFORE reading state or emitting Delta/OpsBroadcast.
    let principal = match &config.auth {
        None => None,
        Some(cfg) => match cfg.authorize_hello(token.as_deref(), &branch) {
            Ok(p) => Some(p),
            Err((code, message)) => return Err(SyncError::Auth { code, message }),
        },
    };

    let (snapshot, checkpoint) = {
        let backend = Arc::clone(backend);
        let branch_name = branch.clone();
        run_blocking(move || {
            let mut guard = lock(&backend);
            let snap = guard.snapshot_branch(&branch_name).map_err(SyncError::Backend)?;
            let ckpt = guard.checkpoint_branch(&branch_name).map_err(SyncError::Backend)?;
            Ok((snap, ckpt))
        })
        .await?
    };

    let server_horizon = snapshot.horizon().clone();
    let needs_reset = !server_horizon.is_empty()
        && (!vv_dominates(&client.vv, &server_horizon) || client_horizon != server_horizon);

    let snapshot_vv = snapshot.vv();
    let base_vv_for_known: VersionVector;
    if needs_reset {
        let ckpt = checkpoint.ok_or_else(|| {
            SyncError::Backend("server has a compaction horizon without a signed checkpoint".to_string())
        })?;
        let post_ops = snapshot.ops_after(&ckpt.vv);
        base_vv_for_known = snapshot_vv;
        proto::send_async(ws, &Message::CheckpointReset { snapshot: ckpt, ops: post_ops }, limits.message).await?;
    } else {
        snapshot.check_prefixes(&client)?;
        base_vv_for_known = vv_max(&client.vv, &snapshot_vv);
        proto::send_async(
            ws,
            &Message::Delta { summary: snapshot.summary(), ops: snapshot.missing_for(&client.vv) },
            limits.message,
        )
        .await?;
    }
    drop(snapshot);

    let pushed = match proto::recv_async(ws, limits.message).await? {
        None => return Ok(()),
        Some(Message::Push { ops }) => ops,
        Some(_) => return Err(SyncError::Protocol("the second message must be Push".to_string())),
    };

    let mut known = base_vv_for_known;
    for op in &pushed {
        let held = known.entry(op.stamp.peer).or_insert(0);
        *held = (*held).max(op.stamp.counter);
    }

    let (merged, broadcast_ops) = authorized_merge(backend, &branch, principal.clone(), pushed).await?;
    proto::send_async(ws, &Message::Ack { ops: merged.missing_for(&known) }, limits.message).await?;
    drop(merged);

    if !broadcast_ops.is_empty() {
        let exclude = (mode == SessionMode::Live).then_some(conn_id);
        lock(hub).broadcast_ops(&branch, exclude, broadcast_ops);
    }

    match mode {
        SessionMode::OneShot => {
            let _ = tokio::time::timeout(limits.close, proto::recv_async(ws, limits.close)).await;
            Ok(())
        }
        SessionMode::Live => serve_live(ws, conn_id, branch, backend, hub, principal, limits).await,
    }
}

async fn serve_live<B: Backend>(
    ws: &mut AsyncSocket,
    conn_id: u64,
    branch: String,
    backend: &Arc<Mutex<B>>,
    hub: &Arc<Mutex<Hub>>,
    principal: Option<Principal>,
    limits: Limits,
) -> Result<(), SyncError> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    lock(hub).register(conn_id, branch.clone(), tx);
    let _guard = LiveGuard { hub: Arc::clone(hub), conn_id };

    let catalogs = {
        let backend = Arc::clone(backend);
        run_blocking(move || lock(&backend).catalogs().map_err(SyncError::Backend)).await?
    };
    let entries: Vec<CatalogEntry> = catalogs
        .iter()
        .map(|(name, data)| CatalogEntry { name: name.clone(), hash: fnv1a64(data), size: data.len() as u64 })
        .collect();
    proto::send_async(ws, &Message::CatalogManifest { entries }, limits.message).await?;
    for (name, data) in catalogs {
        proto::send_async(ws, &Message::CatalogBlob { name, data }, limits.message).await?;
    }

    let initial_presence = lock(hub).presence_list(&branch);
    proto::send_async(ws, &Message::PresenceUpdate { peers: initial_presence }, limits.message).await?;

    loop {
        // First drain all immediately queued outbound broadcasts.
        while let Ok(msg) = rx.try_recv() {
            proto::send_async(ws, &msg, limits.message).await?;
        }

        // Then drain all already-buffered inbound WebSocket frames before awaiting readiness.
        loop {
            match proto::try_recv_async(ws, limits.message).await? {
                None => {
                    if ws.get_ref().has_pending_tls_write() {
                        proto::flush_async(ws, limits.message).await?;
                    }
                    break;
                }
                Some(None) => return Ok(()),
                Some(Some(Message::Push { ops })) => {
                    let (_merged, broadcast_ops) =
                        authorized_merge(backend, &branch, principal.clone(), ops).await?;
                    proto::send_async(ws, &Message::Ack { ops: Vec::new() }, limits.message).await?;
                    if !broadcast_ops.is_empty() {
                        lock(hub).broadcast_ops(&branch, Some(conn_id), broadcast_ops);
                    }
                }
                Some(Some(Message::PresenceUpdate { peers })) => {
                    let entry = peers.into_iter().next();
                    lock(hub).set_presence(conn_id, entry);
                }
                Some(Some(Message::BranchList)) => {
                    let branches = {
                        let backend = Arc::clone(backend);
                        run_blocking(move || lock(&backend).branches().map_err(SyncError::Backend)).await?
                    };
                    proto::send_async(ws, &Message::BranchRefs { branches }, limits.message).await?;
                }
                Some(Some(Message::Error { .. })) => return Ok(()),
                Some(Some(_)) => {
                    return Err(SyncError::Protocol("unexpected message in Live session".to_string()));
                }
            }
        }

        let next_outbound = {
            let mut wait_read = std::pin::pin!(ws.get_mut().wait_readable());
            std::future::poll_fn(|cx| {
                if let std::task::Poll::Ready(msg) = rx.poll_recv(cx) {
                    return std::task::Poll::Ready(Ok(Some(msg)));
                }
                match wait_read.as_mut().poll(cx) {
                    std::task::Poll::Ready(Ok(())) => std::task::Poll::Ready(Ok(None)),
                    std::task::Poll::Ready(Err(e)) => std::task::Poll::Ready(Err(e)),
                    std::task::Poll::Pending => std::task::Poll::Pending,
                }
            })
            .await
            .map_err(|e| SyncError::Net(e.to_string()))?
        };
        if let Some(outbound) = next_outbound {
            let Some(msg) = outbound else { return Ok(()) };
            proto::send_async(ws, &msg, limits.message).await?;
        }
    }
}
