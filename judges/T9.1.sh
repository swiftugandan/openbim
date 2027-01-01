#!/usr/bin/env bash
# Verification for T9.1: schema v2 (ops "schema": 2, _schema == 2, 42 core kinds), unified Material +
# strict Ref Material layers, Site/Foundation/Grid/LineLoad, per-layer wall volumes vs closed form,
# deterministic MaterialDef precedence (via glTF), `bim clash` exclusions, wasm32 build, T7.5 incremental budget.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q --release -p bim-cli || fail "cargo build --release -p bim-cli failed"
bim="$CARGO_TARGET_DIR/release/bim"
"$py" -I -B judges/T9.1/check.py "$bim"
cargo check -q --target wasm32-unknown-unknown -p bim-wasm || fail "cargo check --target wasm32-unknown-unknown -p bim-wasm failed"
echo "T9.1 judge: all checks passed"
