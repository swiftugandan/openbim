#!/usr/bin/env bash
# Verification for T17.3: ISO 19650 sheet composer (conditional North arrow, ISO 5455 scales,
# resolved title block, embedded schedule tables[], overlap validation, and MCP compose_sheet).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py"
cargo build -q -p bim-cli -p bim-mcp || fail "cargo build -p bim-cli -p bim-mcp failed"
bim="$CARGO_TARGET_DIR/debug/bim"
mcp="$CARGO_TARGET_DIR/debug/bim-mcp"
"$py" -I -B judges/T17.3/check.py "$bim" "$mcp"
echo "T17.3 judge: all checks passed"
