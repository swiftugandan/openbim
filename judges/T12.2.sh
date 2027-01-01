#!/usr/bin/env bash
# Verification for T12.2: full IFC4 MEP export (systems, segments with waypoints,
# ports, connectivity, electrical circuits), ifcJSON export, and symmetric parametric
# round-trip import via `bim import`.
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

"$py" -I -B judges/T12.2/check.py fixture "$tmp" || fail "T12.2 fixture generation failed"

"$bim" init "$tmp/src" >/dev/null || fail "bim init src failed"
"$bim" apply "$tmp/src" "$tmp/ops.json" >/dev/null || fail "bim apply ops.json failed"

"$bim" export "$tmp/src" --format ifc --out "$tmp/model.ifc" >/dev/null || fail "bim export --format ifc failed"
"$bim" export "$tmp/src" --format ifcjson --out "$tmp/model.ifc.json" >/dev/null || fail "bim export --format ifcjson failed"
[ -s "$tmp/model.ifc" ] || fail "IFC4 export empty"
[ -s "$tmp/model.ifc.json" ] || fail "ifcJSON export empty"

"$bim" solve "$tmp/src" --trade arch --json >"$tmp/src.arch.json" || fail "src arch solve failed"
"$bim" solve "$tmp/src" --trade mep --json >"$tmp/src.mep.json" || fail "src mep solve failed"

# Round-trip import from IFC4
"$bim" init "$tmp/rt_ifc" >/dev/null || fail "bim init rt_ifc failed"
"$bim" import "$tmp/rt_ifc" "$tmp/model.ifc" >/dev/null || fail "bim import model.ifc failed"
"$bim" solve "$tmp/rt_ifc" --trade arch --json >"$tmp/rt_ifc.arch.json" || fail "rt_ifc arch solve failed"
"$bim" solve "$tmp/rt_ifc" --trade mep --json >"$tmp/rt_ifc.mep.json" || fail "rt_ifc mep solve failed"
"$bim" list "$tmp/rt_ifc" --json >"$tmp/rt_ifc.list.json" || fail "rt_ifc list failed"

# Round-trip import from ifcJSON
"$bim" init "$tmp/rt_json" >/dev/null || fail "bim init rt_json failed"
"$bim" import "$tmp/rt_json" "$tmp/model.ifc.json" >/dev/null || fail "bim import model.ifc.json failed"
"$bim" solve "$tmp/rt_json" --trade arch --json >"$tmp/rt_json.arch.json" || fail "rt_json arch solve failed"
"$bim" solve "$tmp/rt_json" --trade mep --json >"$tmp/rt_json.mep.json" || fail "rt_json mep solve failed"
"$bim" list "$tmp/rt_json" --json >"$tmp/rt_json.list.json" || fail "rt_json list failed"

"$py" -I -B judges/T12.2/check.py check "$tmp" || fail "T12.2 round-trip check failed"
echo "T12.2 judge: all checks passed"
