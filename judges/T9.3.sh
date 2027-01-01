#!/usr/bin/env bash
# Verification for T9.3: roof-attached (gable) walls vs closed-form volumes/areas, mitred RoofPlane assemblies
# (ridge, hip, valley, fascia/soffit/gutter), multi-flight Stair + landing continuity and Railing geometry,
# using trimesh + manifold3d on the glTF export.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
"$py" -I -B judges/T9.3/check.py "$CARGO_TARGET_DIR/debug/bim"
echo "T9.3 judge: all checks passed"
