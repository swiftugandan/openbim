#!/usr/bin/env bash
# Verification for T9.4: the 16 parametric product templates of spec/catalogs.md + embedded parts[] meshes and
# plan symbols, checked with trimesh/manifold3d on the glTF export and the SVG plan; `bim catalog use`
# Material linking/idempotency; strict `bim catalog` validation.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
"$py" -I -B judges/T9.4/check.py "$CARGO_TARGET_DIR/debug/bim"
echo "T9.4 judge: all checks passed"
