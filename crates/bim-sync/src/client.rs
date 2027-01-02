//! Async client end of a `BIMS` exchange (supports `ws://`, `wss://`, in-protocol `Hello` auth,
//! and `CheckpointReset` rebasing).

use std::path::PathBuf;

use crate::checkpoint::Checkpoint;
use crate::error::SyncError;
use crate::log::{OpLog, VersionVector};
use crate::net::{self, Limits};
use crate::op::StampedOp;
use crate::proto::{self, Message, SessionMode};
use crate::tls;

/// Client configuration for `ws://` / `wss://` sync exchanges.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Per-message and close handshake deadlines.
    pub limits: Limits,
    /// Optional auth token transmitted inside the first `Hello` frame (encrypted under TLS when `wss://`).
    pub token: Option<String>,
    /// Target branch name (defaults to `"main"`).
    pub branch: String,
    /// Optional custom CA PEM bundle path for `wss://` (falls back to `BIMS_TLS_CA` env var, then Mozilla roots).
    pub tls_ca: Option<PathBuf>,
}

impl Default for ClientConfig {
    fn default() -> ClientConfig {
        ClientConfig {
            limits: Limits::default(),
            token: None,
            branch: "main".to_string(),
            tls_ca: None,
        }
    }
}

/// Result of a completed sync exchange.
#[derive(Debug, Clone)]
pub struct SyncOutcome {
    /// Ops to merge into local state (when `checkpoint_reset` is `None`), or strictly-post-`VV_c`
    /// server + ack ops (when `checkpoint_reset` is `Some`).
    pub ops: Vec<StampedOp>,
    /// If the server sent `CheckpointReset`, the verified signed checkpoint snapshot at `VV_c`.
    /// Callers must replace their base log with `snapshot` + strictly-post-`VV_c` local ops + `ops`
    /// so compacted tombstones cannot be resurrected.
    pub checkpoint_reset: Option<Checkpoint>,
}

/// Runs one full exchange with `url` using default config (backward-compatible helper).
pub fn exchange(url: &str, peer: u32, local: &OpLog) -> Result<Vec<StampedOp>, SyncError> {
    exchange_with(url, peer, local, Limits::default())
}

/// [`exchange`] with explicit waiting limits (backward-compatible helper).
pub fn exchange_with(url: &str, peer: u32, local: &OpLog, limits: Limits) -> Result<Vec<StampedOp>, SyncError> {
    let outcome = exchange_with_config(
        url,
        peer,
        local,
        &ClientConfig { limits, ..ClientConfig::default() },
    )?;
    if outcome.checkpoint_reset.is_some() {
        return Err(SyncError::Protocol(
            "server required CheckpointReset; use exchange_with_config to handle compaction resets".to_string(),
        ));
    }
    Ok(outcome.ops)
}

/// Runs one full exchange with `url` (`ws://` or `wss://`) and returns a [`SyncOutcome`].
/// **Writes nothing locally**: the caller persists the result atomically.
pub fn exchange_with_config(
    url: &str,
    peer: u32,
    local: &OpLog,
    config: &ClientConfig,
) -> Result<SyncOutcome, SyncError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| SyncError::Net(format!("failed to start async runtime: {e}")))?;
    rt.block_on(exchange_async(url, peer, local, config))
}

/// Async version of [`exchange_with_config`].
pub async fn exchange_async(
    url: &str,
    peer: u32,
    local: &OpLog,
    config: &ClientConfig,
) -> Result<SyncOutcome, SyncError> {
    let parsed = net::parse_sync_url(url)?;
    let tls_cfg = if parsed.tls {
        Some(tls::load_client_config(config.tls_ca.as_deref())?)
    } else {
        None
    };
    let mut ws = net::connect_ws(url, &parsed, tls_cfg, config.limits.message).await?;
    let limits = config.limits;

    proto::send_async(
        &mut ws,
        &Message::Hello {
            peer,
            token: config.token.clone(),
            branch: config.branch.clone(),
            mode: SessionMode::OneShot,
            summary: local.summary(),
            horizon: local.horizon().clone(),
        },
        limits.message,
    )
    .await?;

    let (checkpoint_reset, push_ops, mut received) = match proto::recv_async(&mut ws, limits.message).await? {
        Some(Message::Delta { summary: server, ops }) => {
            local.check_prefixes(&server)?;
            (None, local.missing_for(&server.vv), ops)
        }
        Some(Message::CheckpointReset { snapshot, ops: server_post_ops }) => {
            snapshot
                .verify()
                .map_err(|e| SyncError::Protocol(format!("invalid server checkpoint: {e}")))?;
            // Build server's post-VV_c version vector so we only push strictly-post-VV_c local ops
            // that the server does not already hold.
            let mut server_vv: VersionVector = snapshot.vv.clone();
            for op in &server_post_ops {
                let held = server_vv.entry(op.stamp.peer).or_insert(0);
                *held = (*held).max(op.stamp.counter);
            }
            let push_ops: Vec<StampedOp> = local
                .ops_after(&snapshot.vv)
                .into_iter()
                .filter(|op| op.stamp.counter > server_vv.get(&op.stamp.peer).copied().unwrap_or(0))
                .collect();
            (Some(snapshot), push_ops, server_post_ops)
        }
        Some(Message::AuthError { code, message }) => return Err(SyncError::Auth { code, message }),
        Some(Message::Error { message }) => return Err(SyncError::Remote(message)),
        Some(_) => {
            return Err(SyncError::Protocol(
                "the server answered Hello with something other than Delta or CheckpointReset".to_string(),
            ));
        }
        None => return Err(SyncError::Net("the server closed the connection before answering".to_string())),
    };

    proto::send_async(&mut ws, &Message::Push { ops: push_ops }, limits.message).await?;
    match proto::recv_async(&mut ws, limits.message).await? {
        Some(Message::Ack { ops }) => received.extend(ops),
        Some(Message::AuthError { code, message }) => return Err(SyncError::Auth { code, message }),
        Some(Message::Error { message }) => return Err(SyncError::Remote(message)),
        Some(_) => {
            return Err(SyncError::Protocol(
                "the server answered Push with something other than Ack".to_string(),
            ));
        }
        None => {
            return Err(SyncError::Net(
                "the server closed the connection before acknowledging the push".to_string(),
            ));
        }
    }

    proto::close_async(&mut ws, limits.close).await;
    Ok(SyncOutcome { ops: received, checkpoint_reset })
}
