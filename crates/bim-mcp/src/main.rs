//! The `bim-mcp` binary: `bim-mcp <dir>`.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let [dir] = args.as_slice() else {
        eprintln!("usage: bim-mcp <dir>");
        return ExitCode::from(2);
    };
    let dir = PathBuf::from(dir);
    if let Err(err) = bim_mcp::project::open(&dir) {
        eprintln!("bim-mcp: {err}");
        return ExitCode::from(2);
    }
    if let Err(err) = bim_mcp::serve_stdio(&dir) {
        eprintln!("bim-mcp: {err}");
        return ExitCode::from(3);
    }
    ExitCode::SUCCESS
}
