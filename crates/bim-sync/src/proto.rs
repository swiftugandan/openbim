//! The wire protocol (`PROTOCOL_VERSION = 3`): binary WebSocket frames prefixed with `b"BIMS"`.
//!
//! ```text
//! client                                   server
//!   Hello { peer, token?, branch,
//!           mode, summary, horizon } --->
//!                               <---  AuthError { code: 401|403, message } + Close   (if denied)
//!                               <---  CheckpointReset { snapshot, ops }              (if !vv_dominates(vv, VV_c))
//!                                  OR Delta { summary, ops }
//!   Push { ops }                --->
//!                               <---  AuthError { code: 403, message } + Close       (if write ACL denied)
//!                                  OR Ack { ops }                                    (after durable merge)
//!   Close                       --->
//! ```

use std::io;
use std::time::Duration;

use tokio::time;

use crate::checkpoint::Checkpoint;
use crate::codec::{
    put_bytes, put_len, put_ops, put_opt_str, put_str, put_summary, put_u16, put_u32, put_u64, put_vv, Reader,
};
use crate::error::SyncError;
use crate::log::{Summary, VersionVector};
use crate::net::{AsyncSocket, MAX_MESSAGE_BYTES};
use crate::op::StampedOp;

/// First four bytes of every frame.
pub const MAGIC: &[u8; 4] = b"BIMS";
/// The protocol version a frame carries (v3 adds `Hello { token?, branch, horizon }`, `AuthError`,
/// and `CheckpointReset`).
pub const PROTOCOL_VERSION: u32 = 3;

const TAG_HELLO: u8 = 1;
const TAG_DELTA: u8 = 2;
const TAG_PUSH: u8 = 3;
const TAG_ACK: u8 = 4;
const TAG_ERROR: u8 = 5;
const TAG_OPS_BROADCAST: u8 = 6;
const TAG_PRESENCE_UPDATE: u8 = 7;
const TAG_CATALOG_MANIFEST: u8 = 8;
const TAG_CATALOG_BLOB: u8 = 9;
const TAG_AUTH_ERROR: u8 = 10;
const TAG_CHECKPOINT_RESET: u8 = 11;
const TAG_BRANCH_LIST: u8 = 12;
const TAG_BRANCH_REFS: u8 = 13;

const MODE_ONE_SHOT: u8 = 0;
const MODE_LIVE: u8 = 1;

/// Fewest bytes an encoded [`PresenceEntry`] takes: peer(4) + empty label(4) + color_index(1).
const MIN_PRESENCE_BYTES: usize = 4 + 4 + 1;
/// Fewest bytes an encoded [`CatalogEntry`] takes: empty name(4) + hash(8) + size(8).
const MIN_CATALOG_ENTRY_BYTES: usize = 4 + 8 + 8;
/// Fewest bytes an encoded [`BranchInfo`] takes: empty name(4) + empty head_rev(4) + op_count(8).
const MIN_BRANCH_INFO_BYTES: usize = 4 + 4 + 8;

/// Whether a connection is a one-shot CLI sync or a persistent Studio live session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMode {
    /// CLI `bim sync`: `Hello → Delta|CheckpointReset → Push → Ack → Close`.
    OneShot,
    /// Studio: persistent WebSocket with `OpsBroadcast`, ephemeral `PresenceUpdate`,
    /// and `CatalogManifest`/`CatalogBlob` sync.
    Live,
}

/// Ephemeral presence state for one connected live peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenceEntry {
    /// The peer's CRDT peer id.
    pub peer: u32,
    /// Display label (e.g. `"alice"` or `"P1A"`).
    pub label: String,
    /// Palette index (0..6).
    pub color_index: u8,
}

/// Metadata for one project catalogue file served from `<dir>/catalogs/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    /// Catalogue name (e.g. `"acme"`).
    pub name: String,
    /// 64-bit content hash of the raw catalogue JSON bytes.
    pub hash: u64,
    /// Byte length of the raw catalogue JSON.
    pub size: u64,
}

/// Replicated branch ref metadata exchanged over `BIMS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    /// Branch name (e.g. `"main"`, `"arch"`).
    pub name: String,
    /// Content hash (16 lowercase hex digits) of the branch's head document.
    pub head_rev: String,
    /// Number of stamped CRDT ops in the branch's `OpLog`.
    pub op_count: u64,
}

/// One protocol message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Client to server: identity, optional auth token, branch, session mode, summary, and horizon.
    Hello {
        /// The client's CRDT peer id.
        peer: u32,
        /// Optional authentication token (passed inside TLS when `wss://`).
        token: Option<String>,
        /// Target branch name (defaults to `"main"`).
        branch: String,
        /// Whether this connection is `OneShot` (CLI) or `Live` (Studio).
        mode: SessionMode,
        /// What the client holds.
        summary: Summary,
        /// Client's known compaction horizon `VV_c` (empty if uncompacted).
        horizon: VersionVector,
    },
    /// Server to client: what the server holds, and the edits the client lacks.
    Delta {
        /// What the server holds.
        summary: Summary,
        /// The edits the client's version vector does not cover.
        ops: Vec<StampedOp>,
    },
    /// Client to server: the edits the server lacks.
    Push {
        /// The edits the server's `Delta` summary does not cover.
        ops: Vec<StampedOp>,
    },
    /// Server to client, after the push is durable: edits that arrived since the `Delta`.
    Ack {
        /// Edits above the client's `Hello`, the server's `Delta` and the client's own `Push`.
        ops: Vec<StampedOp>,
    },
    /// Either direction: the exchange failed.
    Error {
        /// Why.
        message: String,
    },
    /// Server to live clients: newly merged edits pushed in real time (no polling).
    OpsBroadcast {
        /// Newly merged stamped ops.
        ops: Vec<StampedOp>,
    },
    /// Bidirectional ephemeral presence (never written to `OpLog` or `doc.oplog`).
    PresenceUpdate {
        /// Connected live peers.
        peers: Vec<PresenceEntry>,
    },
    /// Server to live client: list of project catalogues available under `<dir>/catalogs/`.
    CatalogManifest {
        /// Available catalogue entries.
        entries: Vec<CatalogEntry>,
    },
    /// Server to live client: raw JSON payload for one project catalogue.
    CatalogBlob {
        /// Catalogue name.
        name: String,
        /// Raw UTF-8 JSON bytes.
        data: Vec<u8>,
    },
    /// Server to client: authentication or RBAC authorization failure (`401` or `403`).
    AuthError {
        /// HTTP-equivalent error code (`401` or `403`).
        code: u16,
        /// Human-readable reason.
        message: String,
    },
    /// Server to client: peer's `VV` does not dominate server compaction horizon `VV_c`; client
    /// must reset its base state to `snapshot` at `VV_c` and rebase only strictly-post-`VV_c` ops.
    CheckpointReset {
        /// Signed checkpoint snapshot recording `VV_c`.
        snapshot: Checkpoint,
        /// Strictly-post-`VV_c` ops already present on the server.
        ops: Vec<StampedOp>,
    },
    /// Client to server: request the server's known branch refs.
    BranchList,
    /// Server to client: branch refs sorted alphabetically by name.
    BranchRefs {
        /// Known branches on the server.
        branches: Vec<BranchInfo>,
    },
}

/// The frame for `message`.
pub fn encode(message: &Message) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    put_u32(&mut out, PROTOCOL_VERSION);
    match message {
        Message::Hello { peer, token, branch, mode, summary, horizon } => {
            out.push(TAG_HELLO);
            put_u32(&mut out, *peer);
            put_opt_str(&mut out, token.as_deref());
            put_str(&mut out, branch);
            out.push(match mode {
                SessionMode::OneShot => MODE_ONE_SHOT,
                SessionMode::Live => MODE_LIVE,
            });
            put_summary(&mut out, summary);
            put_vv(&mut out, horizon);
        }
        Message::Delta { summary, ops } => {
            out.push(TAG_DELTA);
            put_summary(&mut out, summary);
            put_ops(&mut out, ops);
        }
        Message::Push { ops } => {
            out.push(TAG_PUSH);
            put_ops(&mut out, ops);
        }
        Message::Ack { ops } => {
            out.push(TAG_ACK);
            put_ops(&mut out, ops);
        }
        Message::Error { message } => {
            out.push(TAG_ERROR);
            put_str(&mut out, message);
        }
        Message::OpsBroadcast { ops } => {
            out.push(TAG_OPS_BROADCAST);
            put_ops(&mut out, ops);
        }
        Message::PresenceUpdate { peers } => {
            out.push(TAG_PRESENCE_UPDATE);
            put_len(&mut out, peers.len());
            for p in peers {
                put_u32(&mut out, p.peer);
                put_str(&mut out, &p.label);
                out.push(p.color_index);
            }
        }
        Message::CatalogManifest { entries } => {
            out.push(TAG_CATALOG_MANIFEST);
            put_len(&mut out, entries.len());
            for e in entries {
                put_str(&mut out, &e.name);
                put_u64(&mut out, e.hash);
                put_u64(&mut out, e.size);
            }
        }
        Message::CatalogBlob { name, data } => {
            out.push(TAG_CATALOG_BLOB);
            put_str(&mut out, name);
            put_bytes(&mut out, data);
        }
        Message::AuthError { code, message } => {
            out.push(TAG_AUTH_ERROR);
            put_u16(&mut out, *code);
            put_str(&mut out, message);
        }
        Message::CheckpointReset { snapshot, ops } => {
            out.push(TAG_CHECKPOINT_RESET);
            snapshot.put_body(&mut out);
            put_ops(&mut out, ops);
        }
        Message::BranchList => {
            out.push(TAG_BRANCH_LIST);
        }
        Message::BranchRefs { branches } => {
            out.push(TAG_BRANCH_REFS);
            put_len(&mut out, branches.len());
            for b in branches {
                put_str(&mut out, &b.name);
                put_str(&mut out, &b.head_rev);
                put_u64(&mut out, b.op_count);
            }
        }
    }
    out
}

/// The message in `frame`, or why it is not one. Total: any bytes give a result, never a panic.
pub fn decode(frame: &[u8]) -> Result<Message, String> {
    let mut r = Reader::new(frame);
    let magic = r.u32().map_err(|_| "not a bim sync frame (too short)".to_string())?;
    if magic.to_le_bytes() != *MAGIC {
        return Err("not a bim sync frame (bad magic)".to_string());
    }
    let version = r.u32()?;
    if version != PROTOCOL_VERSION {
        return Err(format!("unsupported protocol version {version} (this bim speaks {PROTOCOL_VERSION})"));
    }
    let message = match r.u8()? {
        TAG_HELLO => {
            let peer = r.u32()?;
            let token = r.opt_str()?;
            let branch = r.str()?;
            let mode = match r.u8()? {
                MODE_ONE_SHOT => SessionMode::OneShot,
                MODE_LIVE => SessionMode::Live,
                other => return Err(format!("unknown session mode {other}")),
            };
            let summary = r.summary()?;
            let horizon = r.vv()?;
            Message::Hello { peer, token, branch, mode, summary, horizon }
        }
        TAG_DELTA => Message::Delta { summary: r.summary()?, ops: r.ops()? },
        TAG_PUSH => Message::Push { ops: r.ops()? },
        TAG_ACK => Message::Ack { ops: r.ops()? },
        TAG_ERROR => Message::Error { message: r.str()? },
        TAG_OPS_BROADCAST => Message::OpsBroadcast { ops: r.ops()? },
        TAG_PRESENCE_UPDATE => {
            let n = r.count(MIN_PRESENCE_BYTES)?;
            let mut peers = Vec::with_capacity(n);
            for _ in 0..n {
                peers.push(PresenceEntry { peer: r.u32()?, label: r.str()?, color_index: r.u8()? });
            }
            Message::PresenceUpdate { peers }
        }
        TAG_CATALOG_MANIFEST => {
            let n = r.count(MIN_CATALOG_ENTRY_BYTES)?;
            let mut entries = Vec::with_capacity(n);
            for _ in 0..n {
                entries.push(CatalogEntry { name: r.str()?, hash: r.u64()?, size: r.u64()? });
            }
            Message::CatalogManifest { entries }
        }
        TAG_CATALOG_BLOB => Message::CatalogBlob { name: r.str()?, data: r.bytes()? },
        TAG_AUTH_ERROR => Message::AuthError { code: r.u16()?, message: r.str()? },
        TAG_CHECKPOINT_RESET => {
            let snapshot = Checkpoint::read_body(&mut r)?;
            let ops = r.ops()?;
            Message::CheckpointReset { snapshot, ops }
        }
        TAG_BRANCH_LIST => Message::BranchList,
        TAG_BRANCH_REFS => {
            let n = r.count(MIN_BRANCH_INFO_BYTES)?;
            let mut branches = Vec::with_capacity(n);
            for _ in 0..n {
                branches.push(BranchInfo { name: r.str()?, head_rev: r.str()?, op_count: r.u64()? });
            }
            Message::BranchRefs { branches }
        }
        other => return Err(format!("unknown message tag {other}")),
    };
    r.finish()?;
    Ok(message)
}

fn is_would_block(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io_err) if io_err.kind() == io::ErrorKind::WouldBlock)
}

pub(crate) fn net_error(e: tungstenite::Error) -> SyncError {
    SyncError::Net(match e {
        tungstenite::Error::Io(io) => io.to_string(),
        other => other.to_string(),
    })
}

/// Flushes all pending WebSocket + TLS output bytes asynchronously within `limit`.
pub(crate) async fn flush_async(ws: &mut AsyncSocket, limit: Duration) -> Result<(), SyncError> {
    time::timeout(limit, async {
        loop {
            match ws.flush() {
                Ok(()) => {
                    if ws.get_ref().has_pending_tls_write() {
                        ws.get_mut().wait_ready().await.map_err(|e| SyncError::Net(e.to_string()))?;
                        continue;
                    }
                    return Ok(());
                }
                Err(ref e) if is_would_block(e) => {
                    ws.get_mut().wait_ready().await.map_err(|e| SyncError::Net(e.to_string()))?;
                }
                Err(e) => return Err(net_error(e)),
            }
        }
    })
    .await
    .map_err(|_| SyncError::Net("write flush timed out".to_string()))?
}

/// Sends one message as one binary frame and flushes it asynchronously within `limit`.
pub(crate) async fn send_async(ws: &mut AsyncSocket, message: &Message, limit: Duration) -> Result<(), SyncError> {
    let frame = encode(message);
    if frame.len() > MAX_MESSAGE_BYTES {
        return Err(SyncError::Protocol(format!(
            "a message of {} bytes exceeds the limit of {MAX_MESSAGE_BYTES}",
            frame.len()
        )));
    }
    time::timeout(limit, async {
        let mut msg = Some(tungstenite::Message::Binary(frame));
        loop {
            if let Some(m) = msg.take() {
                match ws.write(m) {
                    Ok(()) => break,
                    Err(tungstenite::Error::WriteBufferFull(boxed)) => {
                        msg = Some(boxed);
                        flush_async(ws, limit).await?;
                    }
                    Err(ref e) if is_would_block(e) => break, // queued in tungstenite's out_buffer
                    Err(e) => return Err(net_error(e)),
                }
            }
        }
        loop {
            match ws.flush() {
                Ok(()) => {
                    if ws.get_ref().has_pending_tls_write() {
                        ws.get_mut().wait_ready().await.map_err(|e| SyncError::Net(e.to_string()))?;
                        continue;
                    }
                    return Ok(());
                }
                Err(ref e) if is_would_block(e) => {
                    ws.get_mut().wait_ready().await.map_err(|e| SyncError::Net(e.to_string()))?;
                }
                Err(e) => return Err(net_error(e)),
            }
        }
    })
    .await
    .map_err(|_| SyncError::Net("message send timed out".to_string()))?
}

/// Attempts one non-blocking receive step. Returns `Ok(Some(Some(msg)))` for a decoded frame,
/// `Ok(Some(None))` on clean close, and `Ok(None)` when the socket would block.
pub(crate) async fn try_recv_async(ws: &mut AsyncSocket, limit: Duration) -> Result<Option<Option<Message>>, SyncError> {
    loop {
        match ws.read() {
            Ok(tungstenite::Message::Binary(frame)) => {
                return decode(&frame)
                    .map(|m| Some(Some(m)))
                    .map_err(|why| SyncError::Protocol(format!("bad frame: {why}")));
            }
            Ok(tungstenite::Message::Text(_)) => {
                return Err(SyncError::Protocol("bad frame: text frames are not part of the protocol".to_string()));
            }
            Ok(tungstenite::Message::Ping(_)) => {
                // Tungstenite auto-queued a Pong; flush it promptly.
                let _ = ws.flush();
            }
            Ok(tungstenite::Message::Pong(_) | tungstenite::Message::Frame(_)) => {}
            Ok(tungstenite::Message::Close(_)) => {
                let _ = flush_async(ws, limit).await;
                return Ok(Some(None));
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return Ok(Some(None));
            }
            Err(ref e) if is_would_block(e) => return Ok(None),
            Err(e) => return Err(net_error(e)),
        }
    }
}

/// Receives the next message asynchronously within `limit`.
pub(crate) async fn recv_async(ws: &mut AsyncSocket, limit: Duration) -> Result<Option<Message>, SyncError> {
    time::timeout(limit, async {
        loop {
            if let Some(outcome) = try_recv_async(ws, limit).await? {
                return Ok(outcome);
            }
            ws.get_mut().wait_ready().await.map_err(|e| SyncError::Net(e.to_string()))?;
        }
    })
    .await
    .map_err(|_| SyncError::Net("message receive timed out".to_string()))?
}

/// Politely sends a WebSocket Close frame and drains peer responses up to `limit`.
pub(crate) async fn close_async(ws: &mut AsyncSocket, limit: Duration) {
    let _ = time::timeout(limit, async {
        if ws.close(None).is_err() && !ws.get_ref().has_pending_tls_write() {
            return;
        }
        let _ = flush_async(ws, limit).await;
        for _ in 0..16 {
            match ws.read() {
                Err(ref e) if is_would_block(e) => {
                    if ws.get_mut().wait_ready().await.is_err() {
                        break;
                    }
                }
                Err(_) => break,
                Ok(tungstenite::Message::Close(_)) => {
                    let _ = flush_async(ws, limit).await;
                    break;
                }
                Ok(_) => {}
            }
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use crate::codec::tests::sample_ops;
    use crate::op::{SyncOp, MAX_COUNTER};
    use crate::Stamp;

    fn stamped(counter: u64, peer: u32, op: SyncOp) -> StampedOp {
        StampedOp { stamp: Stamp { counter, peer }, op }
    }

    fn samples() -> Vec<Message> {
        let ops: Vec<StampedOp> =
            sample_ops().into_iter().enumerate().map(|(i, op)| stamped(i as u64 + 1, 7 + (i as u32 % 3), op)).collect();
        let summary = Summary {
            vv: VersionVector::from([(0, 1), (7, 9), (u32::MAX, MAX_COUNTER)]),
            digests: BTreeMap::from([(0, 0xdead_beef), (7, u64::MAX), (u32::MAX, 0)]),
        };
        let key = Checkpoint::generate_signing_key().unwrap();
        let ckpt = Checkpoint::sign(
            VersionVector::from([(1, 5)]),
            vec![stamped(1, 1, SyncOp::Create { name: "W1".into(), kind: "Wall".into() })],
            &key,
        )
        .unwrap();
        vec![
            Message::Hello {
                peer: 42,
                token: None,
                branch: "main".into(),
                mode: SessionMode::OneShot,
                summary: Summary::default(),
                horizon: VersionVector::new(),
            },
            Message::Hello {
                peer: 0,
                token: Some("tok-arch".into()),
                branch: "feat/roof".into(),
                mode: SessionMode::Live,
                summary: summary.clone(),
                horizon: VersionVector::from([(1, 5)]),
            },
            Message::Delta { summary: summary.clone(), ops: vec![] },
            Message::Delta { summary, ops: ops.clone() },
            Message::Push { ops: vec![] },
            Message::Push { ops: ops.clone() },
            Message::Ack { ops: ops.clone() },
            Message::Error { message: "ünï \"cödé\"".to_string() },
            Message::Error { message: String::new() },
            Message::OpsBroadcast { ops: vec![] },
            Message::OpsBroadcast { ops },
            Message::PresenceUpdate { peers: vec![] },
            Message::PresenceUpdate {
                peers: vec![
                    PresenceEntry { peer: 1, label: "alice".to_string(), color_index: 2 },
                    PresenceEntry { peer: 99, label: "bob".to_string(), color_index: 5 },
                ],
            },
            Message::CatalogManifest { entries: vec![] },
            Message::CatalogManifest {
                entries: vec![CatalogEntry { name: "acme".to_string(), hash: 0x1234_5678_9abc_def0, size: 42 }],
            },
            Message::CatalogBlob { name: "acme".to_string(), data: b"{\"catalog\":\"acme\"}".to_vec() },
            Message::AuthError { code: 401, message: "authentication token required".into() },
            Message::AuthError { code: 403, message: "forbidden".into() },
            Message::CheckpointReset {
                snapshot: ckpt,
                ops: vec![stamped(6, 1, SyncOp::Delete { name: "W1".into() })],
            },
            Message::BranchList,
            Message::BranchRefs { branches: vec![] },
            Message::BranchRefs {
                branches: vec![
                    BranchInfo { name: "arch".into(), head_rev: "0123456789abcdef".into(), op_count: 12 },
                    BranchInfo { name: "main".into(), head_rev: "fedcba9876543210".into(), op_count: 4 },
                ],
            },
        ]
    }

    #[test]
    fn every_message_round_trips_and_is_canonical() {
        for m in samples() {
            let frame = encode(&m);
            assert_eq!(&frame[..4], MAGIC);
            assert_eq!(decode(&frame).unwrap(), m);
            assert_eq!(encode(&decode(&frame).unwrap()), frame);
        }
    }

    #[test]
    fn every_truncation_is_an_error() {
        for m in samples() {
            let frame = encode(&m);
            for cut in 0..frame.len() {
                assert!(decode(&frame[..cut]).is_err(), "{m:?} cut at {cut}");
            }
            let mut longer = frame.clone();
            longer.push(0);
            assert!(decode(&longer).is_err());
        }
    }

    #[test]
    fn flipped_bits_never_panic_and_accepted_frames_are_canonical() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for m in samples() {
            let frame = encode(&m);
            for _ in 0..200 {
                let mut broken = frame.clone();
                for _ in 0..=(next() % 4) {
                    let i = (next() as usize) % broken.len();
                    broken[i] ^= 1 << (next() % 8);
                }
                if let Ok(decoded) = decode(&broken) {
                    assert_eq!(encode(&decoded), broken);
                }
            }
        }
        for len in 0..200 {
            let noise: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let _ = decode(&noise);
        }
    }

    #[test]
    fn foreign_and_future_frames_are_refused_with_a_reason() {
        assert!(decode(b"").unwrap_err().contains("too short"));
        assert!(decode(b"GET / HTTP/1.1").unwrap_err().contains("bad magic"));
        let mut future = encode(&Message::Push { ops: vec![] });
        future[4..8].copy_from_slice(&(PROTOCOL_VERSION + 1).to_le_bytes());
        assert!(decode(&future).unwrap_err().contains("unsupported protocol version"));
        let mut legacy = encode(&Message::Push { ops: vec![] });
        legacy[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert!(decode(&legacy).unwrap_err().contains("unsupported protocol version 2"));
        let mut unknown = encode(&Message::Push { ops: vec![] });
        unknown[8] = 99;
        assert!(decode(&unknown).unwrap_err().contains("unknown message tag 99"));
    }

    #[test]
    fn version_vectors_must_be_strictly_ascending() {
        let summary = Summary {
            vv: VersionVector::from([(1, 1), (2, 2)]),
            digests: BTreeMap::from([(1, 11), (2, 22)]),
        };
        let mut frame = encode(&Message::Hello {
            peer: 1,
            token: None,
            branch: "main".into(),
            mode: SessionMode::OneShot,
            summary,
            horizon: VersionVector::new(),
        });
        // Header: magic(4) + ver(4) + tag(1) + peer(4) + opt_token(1) + branch_len(4) + "main"(4) + mode(1) + count(4)
        let first = 4 + 4 + 1 + 4 + 1 + 4 + 4 + 1 + 4;
        let entry = 4 + 8 + 8;
        let second = first + entry;
        let a: Vec<u8> = frame[first..second].to_vec();
        let b: Vec<u8> = frame[second..second + entry].to_vec();
        frame[first..second].copy_from_slice(&b);
        frame[second..second + entry].copy_from_slice(&a);
        assert!(decode(&frame).unwrap_err().contains("ascending"));
        frame[first..second].copy_from_slice(&a);
        frame[second..second + entry].copy_from_slice(&a);
        assert!(decode(&frame).unwrap_err().contains("ascending"));
        let zero = Summary { vv: VersionVector::from([(1, 0)]), digests: BTreeMap::from([(1, 0)]) };
        assert!(decode(&encode(&Message::Hello {
            peer: 1,
            token: None,
            branch: "main".into(),
            mode: SessionMode::OneShot,
            summary: zero,
            horizon: VersionVector::new(),
        }))
        .unwrap_err()
        .contains("out-of-range"));
    }

    #[test]
    fn a_hostile_op_count_does_not_reserve_memory() {
        let mut frame = Vec::new();
        frame.extend_from_slice(MAGIC);
        put_u32(&mut frame, PROTOCOL_VERSION);
        frame.push(TAG_PUSH);
        put_u32(&mut frame, u32::MAX);
        assert!(decode(&frame).unwrap_err().contains("cannot fit"));
    }
}
