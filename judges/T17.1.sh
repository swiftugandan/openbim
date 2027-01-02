#!/usr/bin/env bash
# Verification for T17.1: Elevation/section Opening HLR occlusion, Site earth-cut hatching,
# facade/roof material hatching, Level.name datums, upper-floor stairwell DN + void cross,
# and SectionMarker callouts across SVG, DXF, and PDF.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
"$py" -I -B judges/T17.1/check.py "$bim"
echo "T17.1 judge: all checks passed"
