#!/usr/bin/env bash
# Verification for T16.3: Structural member gravity self-weight (beam, column, chimney),
# top-of-column snapping (zero #2 stub split), masonry wall axial takedown & slenderness checks,
# strip/pad foundation bearing pressure checks (vs PyNite & closed forms), bim-codes rules,
# and MCP structural_utilization.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli -p bim-mcp || fail "cargo build -p bim-cli -p bim-mcp failed"
bim="$CARGO_TARGET_DIR/debug/bim"
mcp="$CARGO_TARGET_DIR/debug/bim-mcp"
[ -x "$bim" ] || fail "binary $bim not built"
[ -x "$mcp" ] || fail "binary $mcp not built"
"$py" -I -B judges/T16.3/check.py "$bim" "$mcp"
echo "T16.3 judge: all checks passed"
