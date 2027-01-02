#!/usr/bin/env bash
# Verification for T27.1: async BIMS TLS (wss://), single in-protocol Hello auth,
# discipline-scoped RBAC, compaction horizon VV_c & CheckpointReset, and compensating undo/redo.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"

echo "==> T27.1 build bim"
cargo build --manifest-path "$ROOT/Cargo.toml" -p bim-cli --bin bim

BIM="$CARGO_TARGET_DIR/debug/bim"

echo "==> T27.1 unit & integration tests"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-store -p bim-sync -p bim-cli

echo "==> T27.1 end-to-end TLS/auth/RBAC/compact/undo oracle checks"
python3 -I "$ROOT/judges/T27.1/check.py" "$BIM"

echo "T27.1 PASS"
