#!/usr/bin/env bash
# Verification for T11.1: ViewSpec bounded plan depth, hidden=on|off, discipline filters & per-layer wall hatches
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
"$py" -I -B judges/T11.1/check.py "$bim"
echo "T11.1 judge: all checks passed"
