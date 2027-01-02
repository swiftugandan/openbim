#!/usr/bin/env bash
# Verification for T16.1: exact per-room host-wall glazing projection, deterministic opening tags,
# complete multi-element BOQ conservation, and v3 Datalog relations (opening_tag, chimney, section_marker).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli -p bim-mcp || fail "cargo build -p bim-cli -p bim-mcp failed"
bim="$CARGO_TARGET_DIR/debug/bim"
mcp="$CARGO_TARGET_DIR/debug/bim-mcp"
[ -x "$bim" ] || fail "binary bim not built"
[ -x "$mcp" ] || fail "binary bim-mcp not built"
"$py" -I -B judges/T16.1/check.py "$bim" "$mcp"
echo "T16.1 judge: all checks passed"
