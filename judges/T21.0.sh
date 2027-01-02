#!/usr/bin/env bash
# Verification for T21.0: schema v4 (55 core kinds, strict typed registry, Product extension bag,
# kernel-only diagnostics, CRDT-safe delete desugaring, stdin `-`, tx_id store grouping,
# GeometryDiagnostic / `bim diagnostics`, catalog material separation, Oakridge v4).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"

cargo build --manifest-path "$ROOT/Cargo.toml" --bin bim --bin bim-mcp
BIM="$CARGO_TARGET_DIR/debug/bim"
MCP="$CARGO_TARGET_DIR/debug/bim-mcp"

echo "==> T21.0 unit & integration tests"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-doc -p bim-schema -p bim-store -p bim-catalog -p bim-sketch

echo "==> T21.0 end-to-end oracle checks"
python3 -I "$ROOT/judges/T21.0/check.py" "$BIM" "$MCP" "$ROOT"

echo "T21.0 PASS"
