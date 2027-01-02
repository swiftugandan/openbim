#!/usr/bin/env bash
# Verification for T15.1: Priority wall-slab layer trimming, RoofOpening voids,
# Chimney multi-part closed 2-manifold geometry, clash exclusions, and symmetric IFC4 round-trip.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"

cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"

"$py" -I -B judges/T15.1/check.py "$bim" || fail "T15.1 python oracle checks failed"
bash judges/T3.1.sh || fail "T3.1 isolation invariance failed"
echo "T15.1 judge: all checks passed"
