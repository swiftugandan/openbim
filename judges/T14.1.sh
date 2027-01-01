#!/usr/bin/env bash
# Verification for T14.1: bim-sync v2 Live sessions (push OpsBroadcast, ephemeral presence
# cleared immediately on disconnect with zero OpLog tombstones, and CatalogManifest/CatalogBlob sync).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
[ -d .oracles/node/node_modules/playwright-core ] || fail "missing playwright-core in .oracles/node"
cargo build -q --release -p bim-cli || fail "cargo build --release -p bim-cli failed"
bim="$CARGO_TARGET_DIR/release/bim"
node judges/T14.1/run.mjs "$bim"
echo "T14.1 judge: all checks passed"
