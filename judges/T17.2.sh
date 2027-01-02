#!/usr/bin/env bash
# Verification for T17.2: Smart annotation layout solver, white text halos, D01/W01 opening tags,
# auto_dims=on|off (default off), and light drafting grey (#8a94a0) dual-bubble GRID.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
"$py" -I -B judges/T17.2/check.py "$bim"
echo "T17.2 judge: all checks passed"
