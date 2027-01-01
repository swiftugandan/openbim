#!/usr/bin/env bash
# Verification for T10.2: native wgpu two-tier PBR renderer (Interactive & Presentation), shadows, MSAA, glass & CLI flags
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
"$py" -I -B judges/T10.2/check.py "$bim"
echo "T10.2 judge: all checks passed"
