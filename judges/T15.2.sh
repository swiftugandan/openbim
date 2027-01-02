#!/usr/bin/env bash
# Verification for T15.2: Roof detailing & attic framing, glazed Opening styles,
# supported StairLanding & return Railing guards, solid-skirt Site terrain,
# clash exclusions, and IFC4 export integrity.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"

cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"

"$py" -I -B judges/T15.2/check.py "$bim" || fail "T15.2 python oracle checks failed"
echo "T15.2 judge: all checks passed"
