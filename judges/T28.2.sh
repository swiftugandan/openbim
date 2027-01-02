#!/usr/bin/env bash
# Verification for T28.2: 18-tool bim-mcp server, bim://doc/diagnostics resource,
# and 7 new Datalog relations via @modelcontextprotocol/sdk over stdio.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

[ -d .oracles/node/node_modules/@modelcontextprotocol/sdk ] || fail "MCP SDK oracle missing"
cargo build -q -p bim-cli -p bim-mcp || fail "cargo build -p bim-cli -p bim-mcp failed"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Snapshot built binaries so concurrent cargo builds cannot replace them mid-run.
cp "$CARGO_TARGET_DIR/debug/bim" "$tmp/bim"
cp "$CARGO_TARGET_DIR/debug/bim-mcp" "$tmp/bim-mcp"
chmod +x "$tmp/bim" "$tmp/bim-mcp"

node "$ROOT/judges/T28.2/judge.mjs" "$tmp/bim" "$tmp/bim-mcp" "$tmp"
echo "T28.2 PASS"
