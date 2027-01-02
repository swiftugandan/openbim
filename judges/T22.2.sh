#!/usr/bin/env bash
# Verification for T22.2: Curved/slanted/piecewise walls, sloped/stepped slabs,
# exterior-cladding clamping, declarative RoofPlane & barrel vaults, wall-aware downpipes,
# stepped foundations & GradingPad cut/fill earthworks.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

echo "[1/4] Running bim-model general_primitives and bim-arch tests..."
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --test general_primitives -p bim-arch --lib -q \
  || fail "general_primitives or bim-arch tests failed"
echo "  [ok] general_primitives + bim-arch passed"

echo "[2/4] Running bim-model --no-default-features lib tests..."
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --no-default-features --lib -q \
  || fail "bim-model --no-default-features lib tests failed"
echo "  [ok] bim-model --no-default-features passed"

echo "[3/4] Running end-to-end CLI verification for T22.2 primitives & GradingPad earthworks..."
tmp=$(mktemp -d -t judge-t222-XXXXXX)
trap 'rm -rf "$tmp"' EXIT

bim_bin=$(cargo build --manifest-path "$ROOT/Cargo.toml" -q -p bim-cli --message-format=json \
  | python3 -c 'import json,sys
exe = None
for line in sys.stdin:
    try:
        m = json.loads(line)
    except Exception:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == "bim" and m.get("executable"):
        exe = m["executable"]
if not exe:
    sys.exit(1)
print(exe)
') || fail "cargo build -p bim-cli failed"
cp "$bim_bin" "$tmp/bim"
bim="$tmp/bim"

python3 - "$bim" "$tmp" <<'PY'
import json, math, os, subprocess, sys

bim, tmp = sys.argv[1], sys.argv[2]

def run_bim(*args, expect_codes=(0,)):
    p = subprocess.run([bim, *args], capture_output=True, text=True)
    if p.returncode not in expect_codes:
        raise AssertionError(f"bim {' '.join(args)} exited {p.returncode}\nstdout: {p.stdout}\nstderr: {p.stderr}")
    return p

def apply_ops(proj, ops):
    fp = os.path.join(tmp, f"ops-{abs(hash(str(ops)))}.json")
    with open(fp, "w") as f:
        json.dump({"schema": 4, "ops": ops}, f)
    run_bim("apply", proj, fp)

def ref(x):
    return {"ref": x}

# 1. Clean end-to-end project exercising every T22.2 primitive + fill pad.
proj = os.path.join(tmp, "proj_fill")
run_bim("init", proj)
ops = [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground"}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "First"}},
    {"op": "create", "id": "M_BRICK", "kind": "Material", "props": {"name": "brick", "conductivity": 0.7, "join_priority": 750}},
    {"op": "create", "id": "M_CAV", "kind": "Material", "props": {"name": "cavity", "conductivity": 0.04, "join_priority": 700}},
    {"op": "create", "id": "M_CORE", "kind": "Material", "props": {"name": "block", "conductivity": 0.5, "join_priority": 500}},
    {"op": "create", "id": "M_CONC", "kind": "Material", "props": {"name": "concrete", "conductivity": 1.4, "join_priority": 600}},
    {"op": "create", "id": "WT_EXT", "kind": "WallType", "props": {
        "layer_thickness": [0.10, 0.05, 0.15],
        "layer_material": [ref("M_BRICK"), ref("M_CAV"), ref("M_CORE")],
        "layer_role": ["cladding", "cavity", "core"],
    }},
    {"op": "create", "id": "WT_ONE", "kind": "WallType", "props": {
        "layer_thickness": [0.25],
        "layer_material": [ref("M_CORE")],
        "layer_role": ["core"],
    }},
    # Curved wall (chord=6, bulge=1 => R=5, theta=4*atan(1/3), h=3, t=0.30)
    {"op": "create", "id": "W_ARC", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_EXT"),
        "x1": 0.0, "y1": 0.0, "x2": 6.0, "y2": 0.0, "height": 3.0, "arc_bulge": 1.0,
    }},
    # Slanted wall (L=6, h=3, t=0.25 => exact vol 4.5 m3)
    {"op": "create", "id": "W_SLANT", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_ONE"),
        "x1": 0.0, "y1": 6.0, "x2": 6.0, "y2": 6.0, "height": 3.0, "slant_angle": 0.2,
    }},
    # Piecewise gable wall (L=10, t=0.25, h=[2.5, 4.5, 2.5] => exact vol 8.75 m3)
    {"op": "create", "id": "W_GABLE", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_ONE"),
        "x1": 0.0, "y1": 12.0, "x2": 10.0, "y2": 12.0, "height": 2.5,
        "top_profile": [0.0, 2.5, 0.5, 4.5, 1.0, 2.5],
    }},
    # Sloped slab (10x6x0.2 => vol 12.0)
    {"op": "create", "id": "S_SLOPE", "kind": "Slab", "props": {
        "level": ref("L0"), "boundary": [0.0, 18.0, 10.0, 18.0, 10.0, 24.0, 0.0, 24.0],
        "thickness": 0.2, "slope": 0.08, "slope_angle": 0.0, "material": ref("M_CONC"),
    }},
    # Stepped slab (8x5x0.2 => vol 8.0)
    {"op": "create", "id": "S_STEP", "kind": "Slab", "props": {
        "level": ref("L0"), "boundary": [15.0, 18.0, 23.0, 18.0, 23.0, 23.0, 15.0, 23.0],
        "thickness": 0.2, "vertex_z_offsets": [0.0, 0.2, 0.4, 0.1], "material": ref("M_CONC"),
    }},
    # Barrel-vault roof (6x8x0.2, R=5.0, half_span=3.0)
    {"op": "create", "id": "R_VAULT", "kind": "Roof", "props": {
        "level": ref("L1"), "fascia_depth": 0.0, "ridge_cap": False,
    }},
    {"op": "create", "id": "RP_VAULT", "kind": "RoofPlane", "props": {
        "roof": ref("R_VAULT"), "boundary": [0.0, 30.0, 6.0, 30.0, 6.0, 38.0, 0.0, 38.0],
        "slope": 0.0, "angle": 0.0, "thickness": 0.2, "eave_elevation": 0.5, "vault_radius": 5.0,
    }},
    # Declarative ridge_elevation + anchor_edge=1 roof
    {"op": "create", "id": "R_DECL", "kind": "Roof", "props": {
        "level": ref("L1"), "fascia_depth": 0.0, "ridge_cap": False,
    }},
    {"op": "create", "id": "RP_DECL", "kind": "RoofPlane", "props": {
        "roof": ref("R_DECL"), "boundary": [15.0, 30.0, 23.0, 30.0, 23.0, 36.0, 15.0, 36.0],
        "slope": 0.5, "angle": 0.0, "thickness": 0.2, "ridge_elevation": 4.0, "anchor_edge": 1,
    }},
    # Flat 40x40 terrain + 10x10 fill GradingPad (elev 2.0, batter 1.5)
    {"op": "create", "id": "SITE", "kind": "Site", "props": {
        "name": "plot", "earth_depth": 1.5,
        "terrain_vertices": [0.0, -50.0, 0.0, 40.0, -50.0, 0.0, 40.0, -10.0, 0.0, 0.0, -10.0, 0.0],
        "terrain_triangles": [0, 1, 2, 0, 2, 3],
    }},
    {"op": "create", "id": "PAD_FILL", "kind": "GradingPad", "props": {
        "site": ref("SITE"), "elevation": 2.0,
        "boundary": [10.0, -40.0, 20.0, -40.0, 20.0, -30.0, 10.0, -30.0],
        "batter_slope": 1.5,
    }},
]
apply_ops(proj, ops)

diag = json.loads(run_bim("diagnostics", proj, "--json").stdout)
assert diag["diagnostics"] == [], f"unexpected diagnostics: {diag}"

arch = json.loads(run_bim("solve", proj, "--trade", "arch", "--json").stdout)
walls = {w["id"]: w for w in arch["walls"]}
slabs = {s["id"]: s for s in arch["slabs"]}
roofs = {r["id"]: r for r in arch["roofs"]}

arc_len = 5.0 * 4.0 * math.atan(1.0 / 3.0)
assert abs(walls["W_ARC"]["volume"] - arc_len * 3.0 * 0.30) < 0.01 * arc_len * 3.0 * 0.30, walls["W_ARC"]
assert abs(walls["W_SLANT"]["volume"] - 4.5) < 1e-6, walls["W_SLANT"]
assert abs(walls["W_GABLE"]["volume"] - 8.75) < 1e-6, walls["W_GABLE"]
assert abs(slabs["S_SLOPE"]["volume"] - 12.0) < 1e-6, slabs["S_SLOPE"]
assert abs(slabs["S_STEP"]["volume"] - 8.0) < 1e-6, slabs["S_STEP"]

want_vault_area = 48.0 * (2.0 * 5.0 * math.asin(3.0 / 5.0) / 6.0)
assert abs(roofs["R_VAULT"]["volume"] - 9.6) < 1e-6, roofs["R_VAULT"]
assert abs(roofs["R_VAULT"]["area"] - want_vault_area) < 1e-4, roofs["R_VAULT"]

want_fill = 200.0 + 120.0 + (1.0 / 3.0) * math.pi * 9.0 * 2.0
assert "site" in arch, f"missing site earthworks in arch JSON: {list(arch.keys())}"
assert abs(arch["site"]["cut_volume_m3"]) < 1e-6, arch["site"]
assert abs(arch["site"]["fill_volume_m3"] - want_fill) < 0.015 * want_fill, f"{arch['site']} vs {want_fill}"

# 2. Cut pad check (elev -2.0, batter 1.5 => exact cut 338.85 m3)
proj_cut = os.path.join(tmp, "proj_cut")
run_bim("init", proj_cut)
apply_ops(proj_cut, [
    {"op": "create", "id": "SITE_C", "kind": "Site", "props": {
        "name": "cut_plot", "earth_depth": 1.5,
        "terrain_vertices": [0.0, 0.0, 0.0, 40.0, 0.0, 0.0, 40.0, 40.0, 0.0, 0.0, 40.0, 0.0],
        "terrain_triangles": [0, 1, 2, 0, 2, 3],
    }},
    {"op": "create", "id": "PAD_CUT", "kind": "GradingPad", "props": {
        "site": ref("SITE_C"), "elevation": -2.0,
        "boundary": [10.0, 10.0, 20.0, 10.0, 20.0, 20.0, 10.0, 20.0],
        "batter_slope": 1.5,
    }},
])
arch_cut = json.loads(run_bim("solve", proj_cut, "--trade", "arch", "--json").stdout)
assert abs(arch_cut["site"]["fill_volume_m3"]) < 1e-6, arch_cut["site"]
assert abs(arch_cut["site"]["cut_volume_m3"] - want_fill) < 0.015 * want_fill, f"{arch_cut['site']} vs {want_fill}"

# 3. Verify diagnostics exit 1 on degenerate arc_bulge / GradingPad missing Site.
proj_bad = os.path.join(tmp, "proj_bad")
run_bim("init", proj_bad)
apply_ops(proj_bad, [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
    {"op": "create", "id": "M0", "kind": "Material", "props": {"name": "block"}},
    {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [ref("M0")], "layer_role": ["core"]}},
    {"op": "create", "id": "W_BAD", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT"),
        "x1": 0.0, "y1": 0.0, "x2": 4.0, "y2": 0.0, "height": 3.0, "arc_bulge": 50.0,
    }},
    {"op": "create", "id": "PAD_BAD", "kind": "GradingPad", "props": {
        "site": ref("MISSING_SITE"), "elevation": 1.0,
        "boundary": [0.0, 0.0, 2.0, 0.0, 2.0, 2.0, 0.0, 2.0],
    }},
])
p_diag = run_bim("diagnostics", proj_bad, "--json", expect_codes=(1,))
bad_codes = {d["code"] for d in json.loads(p_diag.stdout)["diagnostics"]}
assert "geom.invalid_arc_bulge" in bad_codes, bad_codes
assert "geom.dangling_ref" in bad_codes, bad_codes

print("  [ok] CLI end-to-end volumes, barrel vault, diagnostics & GradingPad cut/fill verified")
PY

echo "[4/4] Regression check on examples/oakridge-house..."
house="$ROOT/examples/oakridge-house"
[ -d "$house" ] || fail "missing examples/oakridge-house"
"$bim" diagnostics "$house" --json >"$tmp/oak-diag.json" || fail "Oakridge diagnostics failed"
grep -q '"diagnostics":\[\]' "$tmp/oak-diag.json" || fail "Oakridge diagnostics non-empty: $(cat "$tmp/oak-diag.json")"
"$bim" clash "$house" --json >"$tmp/oak-clash.json" || fail "Oakridge clash failed"
grep -q '"hard":\[\]' "$tmp/oak-clash.json" || fail "Oakridge hard clashes: $(cat "$tmp/oak-clash.json")"
"$bim" solve "$house" --trade arch --json >"$tmp/oak-arch.json" || fail "Oakridge solve arch failed"
echo "  [ok] Oakridge House: 0 diagnostics, 0 hard clashes, arch solve ok"

echo "T22.2 judge: all checks passed"
