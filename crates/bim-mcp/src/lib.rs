//! `bim-mcp`: Model Context Protocol server over stdio for an openbim project (spec/mcp.md).
//!
//! Speaks MCP protocol version [`PROTOCOL_VERSION`] (`2025-06-18`) using newline-delimited
//! JSON-RPC 2.0 messages. Every tool and resource call re-reads `<dir>` from disk so external
//! edits take effect immediately.

#![forbid(unsafe_code)]

pub mod project;
mod render_png;
pub mod resources;
pub mod rpc;
pub mod server;
pub mod tools;
mod tools_ext;
pub mod tx;

use std::io;
use std::path::Path;

pub use server::Server;

/// The MCP protocol version implemented by this server (spec/mcp.md).
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Server name reported in `initialize`.
pub const SERVER_NAME: &str = "bim-mcp";

/// Server version reported in `initialize`.
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Serves MCP requests for `dir` over process stdin/stdout until EOF.
pub fn serve_stdio(dir: &Path) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = Server::new(dir.to_path_buf());
    server.serve(stdin.lock(), stdout.lock())
}

/// Serves MCP requests for `dir` over the given reader/writer pair until EOF.
pub fn serve<R: io::BufRead, W: io::Write>(dir: &Path, reader: R, writer: W) -> io::Result<()> {
    let mut server = Server::new(dir.to_path_buf());
    server.serve(reader, writer)
}
