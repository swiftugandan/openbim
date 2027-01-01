#!/usr/bin/env bash
# Verification for T13.1: Arch engine SlabOpening room subtraction, Space.name, glazing_ratio,
# Material-based wall u_value, openings schedule, and per-material BOQ take-offs against shapely.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q --release -p bim-cli || fail "cargo build --release -p bim-cli failed"
bim="$CARGO_TARGET_DIR/release/bim"
"$py" -I -B judges/T13.1/check.py "$bim"
echo "T13.1 judge: all checks passed"
