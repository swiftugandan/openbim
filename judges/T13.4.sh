#!/usr/bin/env bash
# Verification for T13.4: All v2 code checks in spec/plugins.md, all 4 shipped packs
# (ibc, eurocode, uk-regs, accessibility) pass+fail fixtures, and hot-swappable pack reload.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q --release -p bim-cli || fail "cargo build --release -p bim-cli failed"
bim="$CARGO_TARGET_DIR/release/bim"
"$py" -I -B judges/T13.4/check.py "$bim"
echo "T13.4 judge: all checks passed"
