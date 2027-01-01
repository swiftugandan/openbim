//! The wire protocol: five messages, each one binary WebSocket frame.
//!
//! ```text
//! client                                   server
//!   Hello { peer, summary }     ------>
//!                               <------    Delta { summary, ops }   the server's summary, and the edits
//!                                                              the client's version vector does not cover
//!   Push { ops }                ------>                         the edits the server's vector does not cover
//!                               <------    Ack { ops }         sent only AFTER the server has made the
//!                                                              push durable; the edits that reached the
//!                                                              server between its Delta and the push
//!   Close                       ------>
//! ```
//!
//! A summary is a version vector plus, per peer, a digest of that peer's edits: each side checks that
//! wherever it holds at least as much of a peer's edits as the other, they are the same edits. That
//! turns two copies of a project directory that share a peer id and were edited independently into
//! an error instead of a silent, permanent difference.
//!
//! `Error { message }` may replace any message in either direction and ends the exchange.
//!
//! Every frame is `b"BIMS"`, the protocol version (`u32`, little-endian), a tag byte and the body
//! (see [`crate::codec`] for the encodings). After this exchange the client holds every edit the
//! server held when it stored the push, and the server holds every edit of the client.

use tungstenite::protocol::WebSocket;

use crate::codec::{put_bytes, put_len, put_ops, put_str, put_summary, put_u32, put_u64, Reader};
use crate::error::SyncError;
use crate::log::Summary;
use crate::net::{Deadlined, MAX_MESSAGE_BYTES};
use crate::op::StampedOp;

/// First four bytes of every frame.
pub const MAGIC: &[u8; 4] = b"BIMS";
/// The protocol version a frame carries; a peer that reads another one refuses the frame.
pub const PROTOCOL_VERSION: u32 = 2;

const TAG_HELLO: u8 = 1;
const TAG_DELTA: u8 = 2;
const TAG_PUSH: u8 = 3;
const TAG_ACK: u8 = 4;
const TAG_ERROR: u8 = 5;
const TAG_OPS_BROADCAST: u8 = 6;
const TAG_PRESENCE_UPDATE: u8 = 7;
const TAG_CATALOG_MANIFEST: u8 = 8;
const TAG_CATALOG_BLOB: u8 = 9;

const MODE_ONE_SHOT: u8 = 0;
const MODE_LIVE: u8 = 1;

/// Fewest bytes an encoded [`PresenceEntry`] takes: peer(4) + empty label(4) + color_index(1).
const MIN_PRESENCE_BYTES: usize = 4 + 4 + 1;
/// Fewest bytes an encoded [`CatalogEntry`] takes: empty name(4) + hash(8) + size(8).
const MIN_CATALOG_ENTRY_BYTES: usize = 4 + 8 + 8;

/// Whether a connection is a one-shot CLI sync or a persistent Studio live session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMode {
    /// CLI `bim sync`: `Hello → Delta → Push → Ack → Close`.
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

/// One protocol message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Client to server: who I am, session mode, and what I hold.
    Hello {
        /// The client's CRDT peer id.
        peer: u32,
        /// Whether this connection is `OneShot` (CLI) or `Live` (Studio).
        mode: SessionMode,
        /// What the client holds.
        summary: Summary,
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
    /// Client sends its own entry; server broadcasts all currently connected live peers.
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
}

/// The frame for `message`.
pub fn encode(message: &Message) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    put_u32(&mut out, PROTOCOL_VERSION);
    match message {
        Message::Hello { peer, mode, summary } => {
            out.push(TAG_HELLO);
            put_u32(&mut out, *peer);
            out.push(match mode {
                SessionMode::OneShot => MODE_ONE_SHOT,
                SessionMode::Live => MODE_LIVE,
            });
            put_summary(&mut out, summary);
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
            let mode = match r.u8()? {
                MODE_ONE_SHOT => SessionMode::OneShot,
                MODE_LIVE => SessionMode::Live,
                other => return Err(format!("unknown session mode {other}")),
            };
            Message::Hello { peer, mode, summary: r.summary()? }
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
        other => return Err(format!("unknown message tag {other}")),
    };
    r.finish()?;
    Ok(message)
}

/// A WebSocket over a deadlined TCP stream, the one transport both ends use.
pub(crate) type Socket = WebSocket<Deadlined>;

/// Sends one message as one binary frame and flushes it.
pub(crate) fn send(ws: &mut Socket, message: &Message) -> Result<(), SyncError> {
    let frame = encode(message);
    if frame.len() > MAX_MESSAGE_BYTES {
        return Err(SyncError::Protocol(format!(
            "a message of {} bytes exceeds the limit of {MAX_MESSAGE_BYTES}",
            frame.len()
        )));
    }
    ws.send(tungstenite::Message::Binary(frame)).map_err(net_error)
}

/// Receives the next message. `Ok(None)` when the other side closed the connection (the close
/// reply is sent). Pings and pongs are skipped, a text frame is a protocol error.
pub(crate) fn recv(ws: &mut Socket) -> Result<Option<Message>, SyncError> {
    loop {
        match ws.read() {
            Ok(tungstenite::Message::Binary(frame)) => {
                return decode(&frame).map(Some).map_err(|why| SyncError::Protocol(format!("bad frame: {why}")));
            }
            Ok(tungstenite::Message::Text(_)) => {
                return Err(SyncError::Protocol("bad frame: text frames are not part of the protocol".to_string()));
            }
            Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_) | tungstenite::Message::Frame(_)) => {}
            Ok(tungstenite::Message::Close(_)) => {
                // The reply to a close frame is sent by the next flush.
                let _ = ws.flush();
                return Ok(None);
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => return Ok(None),
            Err(e) => return Err(net_error(e)),
        }
    }
}

/// Result of a short-timeout poll read on a `Live` WebSocket.
pub(crate) enum PollRecv {
    Message(Message),
    Timeout,
    Closed,
}

/// Like [`recv`], but treats socket `TimedOut`/`WouldBlock` as [`PollRecv::Timeout`] so a `Live`
/// connection thread can interleave inbound reads with outbound broadcasts.
pub(crate) fn recv_poll(ws: &mut Socket) -> Result<PollRecv, SyncError> {
    loop {
        match ws.read() {
            Ok(tungstenite::Message::Binary(frame)) => {
                return decode(&frame)
                    .map(PollRecv::Message)
                    .map_err(|why| SyncError::Protocol(format!("bad frame: {why}")));
            }
            Ok(tungstenite::Message::Text(_)) => {
                return Err(SyncError::Protocol("bad frame: text frames are not part of the protocol".to_string()));
            }
            Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_) | tungstenite::Message::Frame(_)) => {}
            Ok(tungstenite::Message::Close(_)) => {
                let _ = ws.flush();
                return Ok(PollRecv::Closed);
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return Ok(PollRecv::Closed);
            }
            Err(tungstenite::Error::Io(ref io))
                if io.kind() == std::io::ErrorKind::TimedOut || io.kind() == std::io::ErrorKind::WouldBlock =>
            {
                return Ok(PollRecv::Timeout);
            }
            Err(e) => return Err(net_error(e)),
        }
    }
}

pub(crate) fn net_error(e: tungstenite::Error) -> SyncError {
    SyncError::Net(match e {
        tungstenite::Error::Io(io) => io.to_string(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use crate::codec::tests::sample_ops;
    use crate::log::VersionVector;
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
        vec![
            Message::Hello { peer: 42, mode: SessionMode::OneShot, summary: Summary::default() },
            Message::Hello { peer: 0, mode: SessionMode::Live, summary: summary.clone() },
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
            for _ in 0..300 {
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
        // Pure noise of every small size.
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
        future[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(decode(&future).unwrap_err().contains("unsupported protocol version 3"));
        let mut legacy = encode(&Message::Push { ops: vec![] });
        legacy[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert!(decode(&legacy).unwrap_err().contains("unsupported protocol version 1"));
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
        let mut frame = encode(&Message::Hello { peer: 1, mode: SessionMode::OneShot, summary });
        // Entries start after magic, version, tag, peer, mode and the count.
        let first = 4 + 4 + 1 + 4 + 1 + 4;
        let entry = 4 + 8 + 8;
        let second = first + entry;
        let a: Vec<u8> = frame[first..second].to_vec();
        let b: Vec<u8> = frame[second..second + entry].to_vec();
        frame[first..second].copy_from_slice(&b);
        frame[second..second + entry].copy_from_slice(&a);
        assert!(decode(&frame).unwrap_err().contains("ascending"));
        // The same entry twice.
        frame[first..second].copy_from_slice(&a);
        frame[second..second + entry].copy_from_slice(&a);
        assert!(decode(&frame).unwrap_err().contains("ascending"));
        // A counter of 0 is not a counter anyone holds.
        let zero = Summary { vv: VersionVector::from([(1, 0)]), digests: BTreeMap::from([(1, 0)]) };
        assert!(decode(&encode(&Message::Hello { peer: 1, mode: SessionMode::OneShot, summary: zero }))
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
