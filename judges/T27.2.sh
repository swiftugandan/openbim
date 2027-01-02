#!/usr/bin/env bash
# Verification for T27.2: named model branches, checkout isolation,
# semantic 3-way merge review (--review/--json), deterministic convergence & live branch sync.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"

echo "==> T27.2 build bim"
cargo build --manifest-path "$ROOT/Cargo.toml" -p bim-cli --bin bim

BIM="$CARGO_TARGET_DIR/debug/bim"

echo "==> T27.2 unit & integration tests"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-store -p bim-sync -p bim-cli --lib --tests

echo "==> T27.2 end-to-end branch/checkout/merge/review/live-sync oracle checks"
python3 -I "$ROOT/judges/T27.2/check.py" "$BIM"

echo "T27.2 PASS"
