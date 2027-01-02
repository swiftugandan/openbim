#!/usr/bin/env bash
# Verification for T21.1: Live bim-solver parametric pass bound to live BIM elements (Stratum 1).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

echo "==> 1. bim-solver tests (Sketch, Sketch3, Expr, parse & solve_exprs)"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-solver \
  || fail "cargo test -p bim-solver failed"

echo "==> 2. bim-model parametric tests (parallel & --no-default-features)"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --test parametric \
  || fail "bim-model parametric tests (parallel) failed"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --no-default-features --test parametric \
  || fail "bim-model parametric tests (--no-default-features) failed"

echo "==> 3. Regression check: T21.2 parallel & rigid Z-shift invariants + wasm32 check"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --test parallel_and_zshift \
  || fail "bim-model parallel_and_zshift failed"
cargo check --manifest-path "$ROOT/Cargo.toml" --target wasm32-unknown-unknown -p bim-wasm \
  || fail "wasm32 check for bim-wasm failed"

echo "==> 4. Build bim CLI"
cargo build --manifest-path "$ROOT/Cargo.toml" -p bim-cli \
  || fail "cargo build -p bim-cli failed"
BIM="$CARGO_TARGET_DIR/debug/bim"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
PROJ="$TMP/proj"
"$BIM" init "$PROJ" || fail "bim init failed"

cat >"$TMP/init.json" <<'JSON'
{
  "schema": 4,
  "ops": [
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 0.0}},
    {"op": "create", "id": "L2", "kind": "Level", "props": {"elevation": 2.5}},
    {"op": "create", "id": "L3", "kind": "Level", "props": {"elevation": 5.0}},
    {"op": "create", "id": "M_CONC", "kind": "Material", "props": {"name": "concrete", "conductivity": 1.4}},
    {"op": "create", "id": "WT", "kind": "WallType", "props": {
      "layer_thickness": [0.20],
      "layer_material": [{"ref": "M_CONC"}],
      "layer_role": ["core"]
    }},
    {"op": "create", "id": "GA", "kind": "Grid", "props": {"label": "A", "x1": 0.0, "y1": -2.0, "x2": 0.0, "y2": 10.0}},
    {"op": "create", "id": "GB", "kind": "Grid", "props": {"label": "B", "x1": 6.0, "y1": -2.0, "x2": 6.0, "y2": 10.0}},
    {"op": "create", "id": "W_SPAN", "kind": "Wall", "props": {
      "level": {"ref": "L1"}, "type": {"ref": "WT"},
      "x1": 0.0, "y1": 0.0, "x2": 6.0, "y2": 0.0, "height": 2.8,
      "grid_a": {"ref": "GA"}, "grid_b": {"ref": "GB"}
    }},
    {"op": "create", "id": "W_ALIGN", "kind": "Wall", "props": {
      "level": {"ref": "L1"}, "type": {"ref": "WT"},
      "x1": 0.0, "y1": 1.0, "x2": 0.0, "y2": 5.0, "height": 2.8
    }},
    {"op": "create", "id": "C_ALIGN_W", "kind": "Constraint", "props": {
      "kind": "align_grid", "a": {"ref": "W_ALIGN"}, "b": {"ref": "GA"}
    }},
    {"op": "create", "id": "COL", "kind": "Column", "props": {
      "x": 0.0, "y": 6.0, "base": {"ref": "L1"}, "top": {"ref": "L2"},
      "section_b": 0.4, "section_h": 0.4, "material": {"ref": "M_CONC"}
    }},
    {"op": "create", "id": "C_ALIGN_COL", "kind": "Constraint", "props": {
      "kind": "align_grid", "a": {"ref": "COL"}, "b": {"ref": "GA"}
    }},
    {"op": "create", "id": "C_EXPR_L2", "kind": "Constraint", "props": {
      "kind": "expr", "a": {"ref": "L1"}, "b": {"ref": "L2"},
      "expr": "b.elevation = a.elevation + 3.2"
    }},
    {"op": "create", "id": "C_DATUM_L3", "kind": "Constraint", "props": {
      "kind": "datum", "a": {"ref": "L2"}, "b": {"ref": "L3"}, "value": 3.0
    }},
    {"op": "create", "id": "ST", "kind": "Stair", "props": {"base": {"ref": "L1"}, "top": {"ref": "L2"}}},
    {"op": "create", "id": "FL1", "kind": "StairFlight", "props": {
      "stair": {"ref": "ST"}, "x": 1.0, "y": 2.0, "angle": 0.0,
      "width": 1.0, "riser_count": 16, "tread": 0.28
    }},
    {"op": "create", "id": "RF", "kind": "Roof", "props": {
      "level": {"ref": "L3"}, "fascia_depth": 0.0, "soffit_width": 0.0, "gutter": false
    }},
    {"op": "create", "id": "RP", "kind": "RoofPlane", "props": {
      "roof": {"ref": "RF"},
      "boundary": [0.0, 0.0, 6.0, 0.0, 6.0, 4.0, 0.0, 4.0],
      "slope": 0.25, "angle": 1.5707963267948966, "thickness": 0.2
    }}
  ]
}
JSON

"$BIM" apply "$PROJ" "$TMP/init.json" || fail "initial bim apply failed"

val0="$("$BIM" validate "$PROJ" --json)" || fail "initial bim validate failed: $val0"
"$BIM" solve "$PROJ" --trade arch --json >"$TMP/solve0.json" || fail "initial bim solve failed"
"$BIM" export "$PROJ" --format gltf --out "$TMP/m0.gltf" || fail "initial bim export gltf failed"

echo "==> 5. Shift Grid GA (x: 0 -> 1.5) and Level L1 (z: 0 -> 1.25)"
cat >"$TMP/shift.json" <<'JSON'
{
  "schema": 4,
  "ops": [
    {"op": "set", "id": "GA", "key": "x1", "value": 1.5},
    {"op": "set", "id": "GA", "key": "x2", "value": 1.5},
    {"op": "set", "id": "L1", "key": "elevation", "value": 1.25}
  ]
}
JSON
"$BIM" apply "$PROJ" "$TMP/shift.json" || fail "shift bim apply failed"

val1="$("$BIM" validate "$PROJ" --json)" || fail "shifted bim validate failed: $val1"
"$BIM" solve "$PROJ" --trade arch --json >"$TMP/solve1.json" || fail "shifted bim solve failed"
"$BIM" export "$PROJ" --format gltf --out "$TMP/m1.gltf" || fail "shifted bim export gltf failed"

echo "==> 6. Add conflicting & invalid constraints; verify ConflictDiagnostic without geometry corruption"
cat >"$TMP/bad.json" <<'JSON'
{
  "schema": 4,
  "ops": [
    {"op": "create", "id": "L_BAD", "kind": "Level", "props": {"elevation": 1.0}},
    {"op": "create", "id": "D_BAD1", "kind": "Constraint", "props": {"kind": "datum", "a": {"ref": "L1"}, "b": {"ref": "L_BAD"}, "value": 3.0}},
    {"op": "create", "id": "D_BAD2", "kind": "Constraint", "props": {"kind": "datum", "a": {"ref": "L1"}, "b": {"ref": "L_BAD"}, "value": 5.0}},
    {"op": "create", "id": "P1", "kind": "Point", "props": {"x": 0.0, "y": 0.0}},
    {"op": "create", "id": "P2", "kind": "Point", "props": {"x": 2.0, "y": 0.0}},
    {"op": "create", "id": "CD_BAD1", "kind": "Constraint", "props": {"kind": "distance", "a": {"ref": "P1"}, "b": {"ref": "P2"}, "value": 3.0}},
    {"op": "create", "id": "CD_BAD2", "kind": "Constraint", "props": {"kind": "distance", "a": {"ref": "P1"}, "b": {"ref": "P2"}, "value": 6.0}},
    {"op": "create", "id": "CE_BAD", "kind": "Constraint", "props": {"kind": "expr", "a": {"ref": "L1"}, "expr": "bad = = 1"}}
  ]
}
JSON
"$BIM" apply "$PROJ" "$TMP/bad.json" || fail "bad constraints bim apply failed"

set +e
val2="$("$BIM" validate "$PROJ" --json)"
rc2=$?
set -e
[ "$rc2" -eq 1 ] || fail "expected bim validate exit 1 with conflicts, got $rc2: $val2"
"$BIM" export "$PROJ" --format gltf --out "$TMP/m2.gltf" || fail "bim export gltf with conflicts failed"

python3 -I - "$TMP" "$val0" "$val1" "$val2" <<'PY'
import json, sys, pathlib

tmp = pathlib.Path(sys.argv[1])
val0, val1, val2 = (json.loads(s) for s in sys.argv[2:5])
assert val0["conflicts"] == [], f"unexpected initial conflicts: {val0}"
assert val1["conflicts"] == [], f"unexpected shifted conflicts: {val1}"

def node_bounds(gltf_path):
    g = json.loads(gltf_path.read_text())
    out = {}
    for node in g.get("nodes", []):
        name = node.get("extras", {}).get("id") or node.get("name")
        mi = node.get("mesh")
        if name is None or mi is None:
            continue
        tr = node.get("translation", [0.0, 0.0, 0.0])
        lo = [float("inf")] * 3
        hi = [float("-inf")] * 3
        for prim in g["meshes"][mi]["primitives"]:
            acc = g["accessors"][prim["attributes"]["POSITION"]]
            # glTF (x, y, z) = model (x, z, -y) relative to node translation
            gx0, gy0, gz0 = acc["min"][0] + tr[0], acc["min"][1] + tr[1], acc["min"][2] + tr[2]
            gx1, gy1, gz1 = acc["max"][0] + tr[0], acc["max"][1] + tr[1], acc["max"][2] + tr[2]
            mlo = [gx0, -gz1, gy0]
            mhi = [gx1, -gz0, gy1]
            for i in range(3):
                lo[i] = min(lo[i], mlo[i])
                hi[i] = max(hi[i], mhi[i])
        out[name] = (lo, hi)
    return out

def close(a, b, tol, msg):
    assert abs(a - b) < tol, f"{msg}: got {a}, expected {b}"

b0 = node_bounds(tmp / "m0.gltf")
b1 = node_bounds(tmp / "m1.gltf")
b2 = node_bounds(tmp / "m2.gltf")

# Initial positions (GA=0, GB=6, L1=0, L2=3.2, L3=6.2)
close(b0["W_SPAN"][0][0], 0.0, 1e-5, "init W_SPAN min x")
close(b0["W_SPAN"][1][0], 6.0, 1e-5, "init W_SPAN max x")
close(0.5 * (b0["W_ALIGN"][0][0] + b0["W_ALIGN"][1][0]), 0.0, 1e-5, "init W_ALIGN cx")
close(0.5 * (b0["COL"][0][0] + b0["COL"][1][0]), 0.0, 1e-5, "init COL cx")
close(b0["RP"][0][2], 6.2, 1e-5, "init RP min z")

# Shifted positions (GA=1.5, GB=6, L1=1.25, L2=4.45, L3=7.45)
close(b1["W_SPAN"][0][0], 1.5, 1e-5, "shift W_SPAN min x")
close(b1["W_SPAN"][1][0], 6.0, 1e-5, "shift W_SPAN max x")
close(0.5 * (b1["W_ALIGN"][0][0] + b1["W_ALIGN"][1][0]), 1.5, 1e-5, "shift W_ALIGN cx")
close(0.5 * (b1["COL"][0][0] + b1["COL"][1][0]), 1.5, 1e-5, "shift COL cx")
close(b1["FL1"][1][2], 4.45, 1e-5, "shift FL1 max z")
close(b1["RP"][0][2], 7.45, 1e-5, "shift RP min z")

# Check arch solve quantities reflect shifted geometry
s0 = json.loads((tmp / "solve0.json").read_text())
s1 = json.loads((tmp / "solve1.json").read_text())
w0 = next(w for w in s0["walls"] if w["id"] == "W_SPAN")
w1 = next(w for w in s1["walls"] if w["id"] == "W_SPAN")
close(w0["volume"], 6.0 * 0.2 * 2.8, 1e-5, "init W_SPAN volume")
close(w1["volume"], 4.5 * 0.2 * 2.8, 1e-5, "shift W_SPAN volume")
st1 = next(st for st in s1["stairs"] if st["id"] == "ST")
close(st1["riser"], 0.2, 1e-5, "shift ST riser")

# Conflicts materialized cleanly without corrupting valid geometry
conflicts = {(c["entity"], c["reason"]) for c in val2["conflicts"]}
for expected in [
    ("D_BAD1", "constraint_unsatisfiable"),
    ("D_BAD2", "constraint_unsatisfiable"),
    ("CD_BAD1", "constraint_unsatisfiable"),
    ("CD_BAD2", "constraint_unsatisfiable"),
    ("CE_BAD", "constraint_invalid_expr"),
]:
    assert expected in conflicts, f"missing conflict {expected} in {conflicts}"

for name in ("W_SPAN", "W_ALIGN", "COL", "FL1", "RP"):
    for i in range(3):
        close(b2[name][0][i], b1[name][0][i], 1e-6, f"conflict uncorrupted {name} lo[{i}]")
        close(b2[name][1][i], b1[name][1][i], 1e-6, f"conflict uncorrupted {name} hi[{i}]")

print("CLI checks OK:", len(conflicts), "conflicts reported, valid geometry uncorrupted")
PY

echo "T21.1 PASS"
