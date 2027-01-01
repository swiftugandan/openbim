#!/usr/bin/env bash
# Verification for T9.2: multi-material 3D Door / Window / CurtainWall assemblies checked with trimesh +
# manifold3d on the glTF export, and `bim clash` opening exclusions vs foreign MEP clashes.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
"$py" -I -B judges/T9.2/check.py "$CARGO_TARGET_DIR/debug/bim"
echo "T9.2 judge: all checks passed"
