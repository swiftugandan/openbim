#!/usr/bin/env bash
# Verification for T13.3: MEP multi-waypoint routed Segments, elbow minor losses vs WNTR,
# `bim route` orthogonal clash elimination, and MCP route_mep / render_view PNG / lintels / v2 Datalog.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q --release -p bim-cli -p bim-mcp || fail "cargo build --release -p bim-cli -p bim-mcp failed"
bim="$CARGO_TARGET_DIR/release/bim"
mcp="$CARGO_TARGET_DIR/release/bim-mcp"
"$py" -I -B judges/T13.3/check.py "$bim" "$mcp"
echo "T13.3 judge: all checks passed"
