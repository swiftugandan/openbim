//! Async TCP/TLS/WebSocket transport with deadlines, and `ws://` / `wss://` URL parsing.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rustls::{ClientConfig, ClientConnection, ServerConfig, ServerConnection};
use tokio::net::TcpStream;
use tokio::time;
use tungstenite::handshake::HandshakeError;
use tungstenite::protocol::{WebSocket, WebSocketConfig};

use crate::error::SyncError;
use crate::tls;

/// Longest a connection attempt to one address may take.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest a handshake or one message (in either direction) may take.
pub(crate) const MESSAGE_TIMEOUT: Duration = Duration::from_secs(15);
/// Longest the closing handshake may take; it is a courtesy, never a requirement.
pub(crate) const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);

/// How long either end waits. The defaults suit `bim`; tests use short ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// For a handshake, and for each message to arrive or be sent.
    pub message: Duration,
    /// For the closing handshake.
    pub close: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { message: MESSAGE_TIMEOUT, close: CLOSE_TIMEOUT }
    }
}

/// Largest message accepted from the other side, and largest one sent.
pub(crate) const MAX_MESSAGE_BYTES: usize = 64 << 20;

/// The WebSocket limits both ends use: one message is one frame, so the frame limit is the
/// message limit.
pub(crate) fn ws_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE_BYTES),
        max_frame_size: Some(MAX_MESSAGE_BYTES),
        ..WebSocketConfig::default()
    }
}

/// A parsed `ws://` or `wss://` URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsUrl {
    /// True for `wss://`, false for `ws://`.
    pub tls: bool,
    /// Host name or IP address (without brackets for IPv6).
    pub host: String,
    /// TCP port (defaults to 80 for `ws://`, 443 for `wss://`).
    pub port: u16,
}

/// Parses a `ws://host[:port][/path]` or `wss://host[:port][/path]` URL.
pub fn parse_sync_url(url: &str) -> Result<WsUrl, SyncError> {
    let usage = |what: &str| SyncError::Usage(format!("`{url}`: {what} (expected ws:// or wss:// host[:port][/path])"));
    let (tls, rest, default_port) = if url.get(..6).map(str::to_ascii_lowercase).as_deref() == Some("wss://") {
        (true, &url[6..], 443u16)
    } else if url.get(..5).map(str::to_ascii_lowercase).as_deref() == Some("ws://") {
        (false, &url[5..], 80u16)
    } else {
        return Err(usage("not a ws:// or wss:// URL"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(usage("user information is not supported"));
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (host, after) = inner.split_once(']').ok_or_else(|| usage("unterminated [address]"))?;
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':').ok_or_else(|| usage("junk after [address]"))?),
        };
        (host, port)
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return Err(usage("no host"));
    }
    let port = match port {
        None => default_port,
        Some(p) => p.parse::<u16>().map_err(|_| usage("the port is not a number from 0 to 65535"))?,
    };
    Ok(WsUrl { tls, host: host.to_string(), port })
}

/// The host and port of a `ws://` or `wss://` URL (port 80 / 443 by default; `[::1]:port` for IPv6).
pub fn parse_ws_url(url: &str) -> Result<(String, u16), SyncError> {
    let parsed = parse_sync_url(url)?;
    Ok((parsed.host, parsed.port))
}

/// Non-blocking `tokio::net::TcpStream` tracking whether the last I/O operation wanted read or
/// write readiness so `tungstenite` and `rustls` can be driven asynchronously without polling.
#[derive(Debug)]
pub(crate) struct NonBlockTcp {
    stream: TcpStream,
    need_read: AtomicBool,
    need_write: AtomicBool,
}

impl NonBlockTcp {
    fn new(stream: TcpStream) -> NonBlockTcp {
        let _ = stream.set_nodelay(true);
        NonBlockTcp {
            stream,
            need_read: AtomicBool::new(false),
            need_write: AtomicBool::new(false),
        }
    }

    /// Awaits TCP readiness matching the most recent `WouldBlock` read/write attempt(s).
    pub(crate) async fn wait_ready(&self) -> io::Result<()> {
        let nr = self.need_read.load(Ordering::Relaxed);
        let nw = self.need_write.load(Ordering::Relaxed);
        if nr && nw {
            std::future::poll_fn(|cx| {
                let mut ready = false;
                if let std::task::Poll::Ready(r) = self.stream.poll_read_ready(cx) {
                    r?;
                    self.need_read.store(false, Ordering::Relaxed);
                    ready = true;
                }
                if let std::task::Poll::Ready(w) = self.stream.poll_write_ready(cx) {
                    w?;
                    self.need_write.store(false, Ordering::Relaxed);
                    ready = true;
                }
                if ready {
                    std::task::Poll::Ready(Ok(()))
                } else {
                    std::task::Poll::Pending
                }
            })
            .await
        } else if nw {
            self.stream.writable().await?;
            self.need_write.store(false, Ordering::Relaxed);
            Ok(())
        } else {
            self.stream.readable().await?;
            self.need_read.store(false, Ordering::Relaxed);
            Ok(())
        }
    }

    /// Awaits TCP readability (or writability when TLS has a blocked write).
    pub(crate) async fn wait_readable(&self) -> io::Result<()> {
        if self.need_write.load(Ordering::Relaxed) {
            std::future::poll_fn(|cx| {
                let mut ready = false;
                if let std::task::Poll::Ready(r) = self.stream.poll_read_ready(cx) {
                    r?;
                    self.need_read.store(false, Ordering::Relaxed);
                    ready = true;
                }
                if let std::task::Poll::Ready(w) = self.stream.poll_write_ready(cx) {
                    w?;
                    self.need_write.store(false, Ordering::Relaxed);
                    ready = true;
                }
                if ready {
                    std::task::Poll::Ready(Ok(()))
                } else {
                    std::task::Poll::Pending
                }
            })
            .await
        } else {
            self.stream.readable().await?;
            self.need_read.store(false, Ordering::Relaxed);
            Ok(())
        }
    }
}

impl Read for NonBlockTcp {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.stream.try_read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.need_read.store(true, Ordering::Relaxed);
                    return Err(e);
                }
                Ok(n) => {
                    self.need_read.store(false, Ordering::Relaxed);
                    return Ok(n);
                }
                Err(e) => return Err(e),
            }
        }
    }
}

impl Write for NonBlockTcp {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            match self.stream.try_write(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.need_write.store(true, Ordering::Relaxed);
                    return Err(e);
                }
                Ok(n) => {
                    self.need_write.store(false, Ordering::Relaxed);
                    return Ok(n);
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Either a plain non-blocking TCP stream or a `rustls` TLS session over one.
pub(crate) enum Transport {
    Plain(NonBlockTcp),
    ServerTls { tcp: NonBlockTcp, tls: Box<ServerConnection> },
    ClientTls { tcp: NonBlockTcp, tls: Box<ClientConnection> },
}

impl Transport {
    pub(crate) fn plain(stream: TcpStream) -> Transport {
        Transport::Plain(NonBlockTcp::new(stream))
    }

    pub(crate) async fn wait_ready(&self) -> io::Result<()> {
        match self {
            Transport::Plain(tcp)
            | Transport::ServerTls { tcp, .. }
            | Transport::ClientTls { tcp, .. } => tcp.wait_ready().await,
        }
    }

    pub(crate) async fn wait_readable(&self) -> io::Result<()> {
        match self {
            Transport::Plain(tcp)
            | Transport::ServerTls { tcp, .. }
            | Transport::ClientTls { tcp, .. } => tcp.wait_readable().await,
        }
    }

    fn wants_write(&self) -> bool {
        match self {
            Transport::Plain(_) => false,
            Transport::ServerTls { tls, .. } => tls.wants_write(),
            Transport::ClientTls { tls, .. } => tls.wants_write(),
        }
    }

    pub(crate) fn has_pending_tls_write(&self) -> bool {
        self.wants_write()
    }
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Transport::Plain(tcp) => tcp.read(buf),
            Transport::ServerTls { tcp, tls } => rustls::Stream::new(tls.as_mut(), tcp).read(buf),
            Transport::ClientTls { tcp, tls } => rustls::Stream::new(tls.as_mut(), tcp).read(buf),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Transport::Plain(tcp) => tcp.write(buf),
            Transport::ServerTls { tcp, tls } => rustls::Stream::new(tls.as_mut(), tcp).write(buf),
            Transport::ClientTls { tcp, tls } => rustls::Stream::new(tls.as_mut(), tcp).write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Transport::Plain(tcp) => tcp.flush(),
            Transport::ServerTls { tcp, tls } => rustls::Stream::new(tls.as_mut(), tcp).flush(),
            Transport::ClientTls { tcp, tls } => rustls::Stream::new(tls.as_mut(), tcp).flush(),
        }
    }
}

pub(crate) type AsyncSocket = WebSocket<Transport>;

/// Connects asynchronously to `host:port` within [`CONNECT_TIMEOUT`].
pub(crate) async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, SyncError> {
    let target = (host, port);
    let stream = time::timeout(CONNECT_TIMEOUT, TcpStream::connect(target))
        .await
        .map_err(|_| SyncError::Net(format!("timed out connecting to {host}:{port}")))?
        .map_err(|e| SyncError::Net(format!("cannot connect to {host}:{port}: {e}")))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// Completes a server-side TLS + WebSocket handshake within `limit`.
pub(crate) async fn accept_ws(
    stream: TcpStream,
    tls_cfg: Option<Arc<ServerConfig>>,
    limit: Duration,
) -> Result<AsyncSocket, SyncError> {
    time::timeout(limit, async {
        let transport = match tls_cfg {
            None => Transport::plain(stream),
            Some(cfg) => {
                let mut tcp = NonBlockTcp::new(stream);
                let mut tls = ServerConnection::new(cfg)
                    .map_err(|e| SyncError::Net(format!("TLS server init failed: {e}")))?;
                while tls.is_handshaking() {
                    match tls.complete_io(&mut tcp) {
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            tcp.wait_ready().await.map_err(|e| SyncError::Net(format!("TLS I/O error: {e}")))?;
                        }
                        Err(e) => return Err(SyncError::Net(format!("TLS handshake failed: {e}"))),
                    }
                }
                Transport::ServerTls { tcp, tls: Box::new(tls) }
            }
        };
        let mut pending = tungstenite::accept_with_config(transport, Some(ws_config()));
        loop {
            match pending {
                Ok(ws) => return Ok(ws),
                Err(HandshakeError::Interrupted(mid)) => {
                    mid.get_ref()
                        .get_ref()
                        .wait_ready()
                        .await
                        .map_err(|e| SyncError::Net(format!("WebSocket handshake I/O error: {e}")))?;
                    pending = mid.handshake();
                }
                Err(HandshakeError::Failure(e)) => {
                    return Err(SyncError::Net(format!("WebSocket handshake failed: {e}")));
                }
            }
        }
    })
    .await
    .map_err(|_| SyncError::Net("handshake timed out".to_string()))?
}

/// Completes a client-side (optional TLS) + WebSocket handshake within `limit`.
pub(crate) async fn connect_ws(
    url: &str,
    parsed: &WsUrl,
    tls_cfg: Option<Arc<ClientConfig>>,
    limit: Duration,
) -> Result<AsyncSocket, SyncError> {
    let stream = connect_tcp(&parsed.host, parsed.port).await?;
    time::timeout(limit, async {
        let transport = if parsed.tls {
            let cfg = tls_cfg.ok_or_else(|| SyncError::Net("TLS client config missing".to_string()))?;
            let server_name = tls::server_name(&parsed.host)?;
            let mut tcp = NonBlockTcp::new(stream);
            let mut tls = ClientConnection::new(cfg, server_name)
                .map_err(|e| SyncError::Net(format!("TLS client init failed: {e}")))?;
            while tls.is_handshaking() {
                match tls.complete_io(&mut tcp) {
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        tcp.wait_ready().await.map_err(|e| SyncError::Net(format!("TLS I/O error: {e}")))?;
                    }
                    Err(e) => return Err(SyncError::Net(format!("TLS handshake with {url} failed: {e}"))),
                }
            }
            Transport::ClientTls { tcp, tls: Box::new(tls) }
        } else {
            Transport::plain(stream)
        };
        let mut pending = tungstenite::client::client_with_config(url, transport, Some(ws_config()));
        loop {
            match pending {
                Ok((ws, _)) => return Ok(ws),
                Err(HandshakeError::Interrupted(mid)) => {
                    mid.get_ref()
                        .get_ref()
                        .wait_ready()
                        .await
                        .map_err(|e| SyncError::Net(format!("WebSocket handshake I/O error: {e}")))?;
                    pending = mid.handshake();
                }
                Err(HandshakeError::Failure(e)) => {
                    return Err(SyncError::Net(format!("WebSocket handshake with {url} failed: {e}")));
                }
            }
        }
    })
    .await
    .map_err(|_| SyncError::Net(format!("WebSocket handshake with {url} timed out")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(url: &str) -> Result<(String, u16), String> {
        parse_ws_url(url).map_err(|e| e.to_string())
    }

    #[test]
    fn urls_split_into_host_and_port() {
        assert_eq!(parse("ws://127.0.0.1:8080"), Ok(("127.0.0.1".into(), 8080)));
        assert_eq!(parse("ws://example.org"), Ok(("example.org".into(), 80)));
        assert_eq!(parse("WS://Example.org:9/p/a?q#f"), Ok(("Example.org".into(), 9)));
        assert_eq!(parse("ws://[::1]:7"), Ok(("::1".into(), 7)));
        assert_eq!(parse("ws://[::1]/x"), Ok(("::1".into(), 80)));
        assert_eq!(parse("ws://localhost:0/"), Ok(("localhost".into(), 0)));
        assert_eq!(
            parse_sync_url("wss://127.0.0.1:8443/sync").unwrap(),
            WsUrl { tls: true, host: "127.0.0.1".into(), port: 8443 }
        );
        assert_eq!(
            parse_sync_url("WSS://example.org").unwrap(),
            WsUrl { tls: true, host: "example.org".into(), port: 443 }
        );
    }

    #[test]
    fn bad_urls_are_usage_errors() {
        for url in [
            "", "ws", "ws:/x", "http://x", "x:80", "ws://", "ws://:80", "ws://x:", "ws://x:99999",
            "ws://x:abc", "ws://u@x", "ws://[::1", "ws://[::1]x", "ws://[]:1", "wss://", "wss://u@x",
        ] {
            let result = parse_ws_url(url);
            assert!(matches!(result, Err(SyncError::Usage(_))), "{url:?}: {result:?}");
        }
    }
}
