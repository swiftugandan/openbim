#!/usr/bin/env bash
# Verification for T18.1: native wgpu triplanar procedural PBR textures, ACES tone mapping,
# indirect bounce lighting, luminaire interior fills & radial terrain horizon fade.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
"$py" -I -B judges/T18.1/check.py "$bim"
echo "T18.1 judge: all checks passed"
