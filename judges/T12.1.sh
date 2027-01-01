#!/usr/bin/env bash
# Verification for T12.1: full IFC4 architectural, structural-shell & site export
# with 3D openings, spaces, coverings, stairs, railings, ramps, curtain walls,
# roofs, footings, grids, site terrain/TrueNorth, and extension proxies.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

"$py" -I -B judges/T12.1/check.py fixture "$tmp" || fail "T12.1 fixture generation failed"

"$bim" init "$tmp/proj" >/dev/null || fail "bim init failed"
"$bim" apply "$tmp/proj" "$tmp/ops.json" >/dev/null || fail "bim apply failed"
"$bim" export "$tmp/proj" --format ifc --out "$tmp/model.ifc" >/dev/null || fail "bim export --format ifc failed"
[ -s "$tmp/model.ifc" ] || fail "IFC export wrote no file"

# GlobalId stability check: exporting twice must produce identical GlobalIds.
"$bim" export "$tmp/proj" --format ifc --out "$tmp/model2.ifc" >/dev/null || fail "second bim export failed"
[ -s "$tmp/model2.ifc" ] || fail "second IFC export wrote no file"

"$py" -I -B judges/T12.1/check.py check "$tmp/model.ifc" "$tmp/model2.ifc" || fail "T12.1 IFC4 check failed"
echo "T12.1 judge: all checks passed"
