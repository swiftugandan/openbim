#!/usr/bin/env bash
# Verification for T11.2: typed bim-draw vector IR, architectural symbology, annotations & Unicode PDF fonts
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
"$py" -I -B judges/T11.2/check.py "$bim"
echo "T11.2 judge: all checks passed"
