#!/usr/bin/env bash
# Verification for T22.3: Parametric AssemblyDefinition/AssemblyInstance,
# confined read-only ModelLink (dir + .ifc), and Phase/DesignOption filtering.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

echo "[1/4] Running bim-model and bim-arch tests..."
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model -p bim-arch --lib -q \
  || fail "bim-model or bim-arch tests failed"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --no-default-features --lib -q phase \
  || fail "bim-model --no-default-features phase tests failed"
echo "  [ok] unit tests passed"

echo "[2/4] Building bim binary..."
tmp=$(mktemp -d -t judge-t223-XXXXXX)
trap 'rm -rf "$tmp"' EXIT

bim_bin=$(cargo build --manifest-path "$ROOT/Cargo.toml" -q -p bim-model -p bim-cli --bin bim --message-format=json \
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
echo "  [ok] snapshotted bim binary"

echo "[3/4] Running end-to-end verification (assemblies, ModelLink, confinement, cycles, phases/options)..."
python3 - "$bim" "$tmp" <<'PY'
import json, os, struct, subprocess, sys, zlib

bim, tmp = sys.argv[1], sys.argv[2]

def run_bim(*args, expect_codes=(0,), timeout=60):
    p = subprocess.run([bim, *args], capture_output=True, text=True, timeout=timeout)
    if p.returncode not in expect_codes:
        raise AssertionError(
            f"bim {' '.join(args)} exited {p.returncode} (expected {expect_codes})\n"
            f"stdout: {p.stdout}\nstderr: {p.stderr}"
        )
    return p

_op_seq = 0
def apply_ops(proj, ops):
    global _op_seq
    _op_seq += 1
    fp = os.path.join(tmp, f"ops-{_op_seq}.json")
    with open(fp, "w") as f:
        json.dump({"schema": 4, "ops": ops}, f)
    run_bim("apply", proj, fp)

def ref(x):
    return {"ref": x}

def mat_translate(x, y, z):
    return [1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            float(x), float(y), float(z), 1.0]

def read_png_rgb(path):
    with open(path, "rb") as f:
        data = f.read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", f"{path} is not a PNG"
    pos = 8
    idat = bytearray()
    width = height = 0
    color_type = bit_depth = None
    while pos < len(data):
        length = struct.unpack(">I", data[pos:pos+4])[0]
        ctype = data[pos+4:pos+8]
        chunk = data[pos+8:pos+8+length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type = struct.unpack(">IIBB", chunk[:10])
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break
    assert bit_depth == 8 and color_type == 2, f"unexpected PNG format {bit_depth}/{color_type}"
    raw = zlib.decompress(bytes(idat))
    stride = width * 3
    out = bytearray(height * stride)
    def paeth(a, b, c):
        p = a + b - c
        pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
        if pa <= pb and pa <= pc: return a
        if pb <= pc: return b
        return c
    src = 0
    for y in range(height):
        flt = raw[src]; src += 1
        row_start = y * stride
        prev_start = (y - 1) * stride
        for x in range(stride):
            v = raw[src]; src += 1
            a = out[row_start + x - 3] if x >= 3 else 0
            b = out[prev_start + x] if y > 0 else 0
            c = out[prev_start + x - 3] if (y > 0 and x >= 3) else 0
            if flt == 0: val = v
            elif flt == 1: val = (v + a) & 0xFF
            elif flt == 2: val = (v + b) & 0xFF
            elif flt == 3: val = (v + ((a + b) >> 1)) & 0xFF
            elif flt == 4: val = (v + paeth(a, b, c)) & 0xFF
            else: raise AssertionError(f"bad PNG filter {flt}")
            out[row_start + x] = val
    return width, height, bytes(out)

def diff_fraction(p1, p2):
    w1, h1, d1 = read_png_rgb(p1)
    w2, h2, d2 = read_png_rgb(p2)
    assert (w1, h1) == (w2, h2)
    total = w1 * h1
    diff = 0
    for i in range(0, len(d1), 3):
        if abs(d1[i] - d2[i]) + abs(d1[i+1] - d2[i+1]) + abs(d1[i+2] - d2[i+2]) > 15:
            diff += 1
    return diff / total

# ------------------------------------------------------------------
# A. AssemblyDefinition & AssemblyInstance with isolated overrides
# ------------------------------------------------------------------
p_asm = os.path.join(tmp, "proj_asm")
run_bim("init", p_asm)
apply_ops(p_asm, [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground"}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "First"}},
    {"op": "create", "id": "L2", "kind": "Level", "props": {"elevation": 6.0, "name": "Second"}},
    {"op": "create", "id": "M_CONC", "kind": "Material", "props": {"name": "concrete", "base_color": "#888888"}},
    {"op": "create", "id": "M_STEEL", "kind": "Material", "props": {"name": "steel", "base_color": "#cc3333"}},
    {"op": "create", "id": "Col", "kind": "Column", "props": {
        "x": 0.0, "y": 0.0, "base": ref("L0"), "top": ref("L1"),
        "section_b": 0.3, "section_h": 0.3, "material": ref("M_CONC"),
    }},
    {"op": "create", "id": "ModDef", "kind": "AssemblyDefinition", "props": {
        "name": "Module", "members": [ref("Col")],
    }},
    {"op": "create", "id": "InstA", "kind": "AssemblyInstance", "props": {
        "definition": ref("ModDef"),
        "transform": mat_translate(0.0, 0.0, 0.0),
        "overrides": ["Col:section_b=0.6", "Col:material=M_STEEL"],
    }},
    {"op": "create", "id": "InstB", "kind": "AssemblyInstance", "props": {
        "definition": ref("ModDef"),
        "level": ref("L2"),
        "transform": mat_translate(10.0, 0.0, 0.0),
    }},
])

arch = json.loads(run_bim("solve", p_asm, "--trade", "arch", "--json").stdout)
boq = {(r["category"], r["material"], r["unit"]): r["quantity"] for r in arch["boq"]}
# InstA/Col: 0.6 * 0.3 * 3.0 = 0.54 m3 (M_STEEL)
# InstB/Col: 0.3 * 0.3 * 3.0 = 0.27 m3 (M_CONC)
assert abs(boq[("column", "M_STEEL", "m3")] - 0.54) < 1e-6, f"unexpected boq: {boq}"
assert abs(boq[("column", "M_CONC", "m3")] - 0.27) < 1e-6, f"unexpected boq: {boq}"

# Template column must remain completely unmutated.
col_show = json.loads(run_bim("show", p_asm, "Col", "--json").stdout)
assert col_show["props"]["section_b"] == 0.3, col_show
assert col_show["props"]["material"] == {"ref": "M_CONC"}, col_show

# Clash against InstB/Col at (10, 0, 6..9).
apply_ops(p_asm, [
    {"op": "create", "id": "L3", "kind": "Level", "props": {"elevation": 9.0, "name": "Roof"}},
    {"op": "create", "id": "Foreign", "kind": "Column", "props": {
        "x": 10.0, "y": 0.0, "base": ref("L2"), "top": ref("L3"),
        "section_b": 0.5, "section_h": 0.5,
    }},
])
c_asm = run_bim("clash", p_asm, "--json", expect_codes=(1,))
c_asm_j = json.loads(c_asm.stdout)
assert any({"Foreign", "InstB/Col"} == {h["a"], h["b"]} for h in c_asm_j["hard"]), c_asm_j
# Move Foreign clear -> exit 0.
apply_ops(p_asm, [{"op": "set", "id": "Foreign", "key": "x", "value": 30.0}])
run_bim("clash", p_asm, "--json", expect_codes=(0,))

# Cyclic assembly emits GeometryDiagnostic without hanging.
p_asm_cyc = os.path.join(tmp, "proj_asm_cyc")
run_bim("init", p_asm_cyc)
apply_ops(p_asm_cyc, [
    {"op": "create", "id": "DefA", "kind": "AssemblyDefinition", "props": {"name": "A", "members": []}},
    {"op": "create", "id": "DefB", "kind": "AssemblyDefinition", "props": {"name": "B", "members": []}},
    {"op": "create", "id": "IA", "kind": "AssemblyInstance", "props": {"definition": ref("DefA"), "transform": mat_translate(0,0,0)}},
    {"op": "create", "id": "IB", "kind": "AssemblyInstance", "props": {"definition": ref("DefB"), "transform": mat_translate(0,0,0)}},
    {"op": "set", "id": "DefA", "key": "members", "value": [ref("IB")]},
    {"op": "set", "id": "DefB", "key": "members", "value": [ref("IA")]},
])
d_cyc = json.loads(run_bim("diagnostics", p_asm_cyc, "--json", expect_codes=(1,)).stdout)
assert any(d["code"] == "geom.cyclic_assembly" for d in d_cyc["diagnostics"]), d_cyc
print("  [ok] AssemblyDefinition/AssemblyInstance isolation, BOQ, clash & cycle diagnostics")

# ------------------------------------------------------------------
# B. Confined read-only ModelLink (project dir AND .ifc submodel)
# ------------------------------------------------------------------
p_host = os.path.join(tmp, "proj_host")
p_sub = os.path.join(p_host, "sub")
run_bim("init", p_host)
run_bim("init", p_sub)
apply_ops(p_sub, [
    {"op": "create", "id": "SL0", "kind": "Level", "props": {"elevation": 0.0, "name": "G"}},
    {"op": "create", "id": "SL1", "kind": "Level", "props": {"elevation": 3.0, "name": "F"}},
    {"op": "create", "id": "SubCol", "kind": "Column", "props": {
        "x": 0.0, "y": 0.0, "base": ref("SL0"), "top": ref("SL1"),
        "section_b": 0.6, "section_h": 0.6,
    }},
])
sub_hash_before = run_bim("hash", p_sub).stdout.strip()

apply_ops(p_host, [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "G"}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "F"}},
    {"op": "create", "id": "HostCol", "kind": "Column", "props": {
        "x": 2.0, "y": 0.0, "base": ref("L0"), "top": ref("L1"),
        "section_b": 0.6, "section_h": 0.6,
    }},
    {"op": "create", "id": "LinkDir", "kind": "ModelLink", "props": {
        "path": "sub", "discipline": "struct", "transform": mat_translate(2.0, 0.0, 0.0), "active": True,
    }},
    {"op": "create", "id": "LinkOff", "kind": "ModelLink", "props": {
        "path": "sub", "discipline": "mep", "transform": mat_translate(2.0, 0.0, 0.0), "active": False,
    }},
])
c_dir = json.loads(run_bim("clash", p_host, "--json", expect_codes=(1,)).stdout)
assert len(c_dir["hard"]) == 1, f"expected 1 clash (inactive link ignored), got {c_dir}"
assert {c_dir["hard"][0]["a"], c_dir["hard"][0]["b"]} == {"HostCol", "LinkDir/SubCol"}, c_dir
assert run_bim("hash", p_sub).stdout.strip() == sub_hash_before, "linked project mutated!"

# Move linked dir clear -> exit 0.
apply_ops(p_host, [{"op": "set", "id": "LinkDir", "key": "transform", "value": mat_translate(20.0, 0.0, 0.0)}])
run_bim("clash", p_host, "--json", expect_codes=(0,))

# Export submodel to IFC inside host dir and link via ModelLink (.ifc).
ifc_path = os.path.join(p_host, "sub.ifc")
run_bim("export", p_sub, "--format", "ifc", "--out", ifc_path)
p_host_ifc = os.path.join(tmp, "proj_host_ifc")
run_bim("init", p_host_ifc)
os.link(ifc_path, os.path.join(p_host_ifc, "sub.ifc"))
apply_ops(p_host_ifc, [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "G"}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "F"}},
    {"op": "create", "id": "HostCol", "kind": "Column", "props": {
        "x": 2.0, "y": 0.0, "base": ref("L0"), "top": ref("L1"),
        "section_b": 0.6, "section_h": 0.6,
    }},
    {"op": "create", "id": "LinkIfc", "kind": "ModelLink", "props": {
        "path": "sub.ifc", "discipline": "struct", "transform": mat_translate(2.0, 0.0, 0.0), "active": True,
    }},
])
c_ifc = json.loads(run_bim("clash", p_host_ifc, "--json", expect_codes=(1,)).stdout)
assert any(h["a"].startswith("LinkIfc/") or h["b"].startswith("LinkIfc/") for h in c_ifc["hard"]), c_ifc
apply_ops(p_host_ifc, [{"op": "set", "id": "LinkIfc", "key": "transform", "value": mat_translate(20.0, 0.0, 0.0)}])
run_bim("clash", p_host_ifc, "--json", expect_codes=(0,))
print("  [ok] ModelLink dir + .ifc read-only mount and cross-discipline clash detection")

# ------------------------------------------------------------------
# C. Path traversal, escaping symlink rejection (exit 2), cycle detection
# ------------------------------------------------------------------
outside = os.path.join(tmp, "outside_proj")
run_bim("init", outside)
p_trav = os.path.join(tmp, "proj_trav")
run_bim("init", p_trav)
apply_ops(p_trav, [
    {"op": "create", "id": "BadTrav", "kind": "ModelLink", "props": {"path": "../outside_proj", "discipline": "struct"}},
])
run_bim("clash", p_trav, "--json", expect_codes=(2,))

p_sym = os.path.join(tmp, "proj_sym")
run_bim("init", p_sym)
os.symlink(outside, os.path.join(p_sym, "escape_sym"))
apply_ops(p_sym, [
    {"op": "create", "id": "BadSym", "kind": "ModelLink", "props": {"path": "escape_sym", "discipline": "struct"}},
])
run_bim("clash", p_sym, "--json", expect_codes=(2,))

# Cyclic link graph A -> B -> A inside --link-root
p_cyc_a = os.path.join(tmp, "cyc_a")
p_cyc_b = os.path.join(p_cyc_a, "cyc_b")
run_bim("init", p_cyc_a)
run_bim("init", p_cyc_b)
os.symlink(p_cyc_a, os.path.join(p_cyc_b, "back_a"))
apply_ops(p_cyc_a, [
    {"op": "create", "id": "ToB", "kind": "ModelLink", "props": {"path": "cyc_b", "discipline": "arch"}},
])
apply_ops(p_cyc_b, [
    {"op": "create", "id": "ToA", "kind": "ModelLink", "props": {"path": "back_a", "discipline": "arch"}},
])
d_lcyc = json.loads(run_bim("diagnostics", p_cyc_a, "--json", expect_codes=(1,), timeout=20).stdout)
assert any(d["code"] == "geom.cyclic_link" for d in d_lcyc["diagnostics"]), d_lcyc
print("  [ok] ModelLink path-traversal, escaping-symlink (exit 2) & cycle detection")

# ------------------------------------------------------------------
# D. Phase & DesignOption filtering (bim render pixel diff + bim clash + bim export)
# ------------------------------------------------------------------
p_phase = os.path.join(tmp, "proj_phase")
run_bim("init", p_phase)
apply_ops(p_phase, [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground"}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "First"}},
    {"op": "create", "id": "P_EX", "kind": "Phase", "props": {"name": "Existing", "order": 1}},
    {"op": "create", "id": "P_RENO", "kind": "Phase", "props": {"name": "Renovation", "order": 2}},
    {"op": "create", "id": "P_EXT", "kind": "Phase", "props": {"name": "Extension", "order": 3}},
    {"op": "create", "id": "OptA", "kind": "DesignOption", "props": {"name": "OptA", "set": "Facade", "is_primary": True}},
    {"op": "create", "id": "OptB", "kind": "DesignOption", "props": {"name": "OptB", "set": "Facade", "is_primary": False}},
    {"op": "create", "id": "M_RED", "kind": "Material", "props": {"name": "red_brick", "base_color": "#cc2222"}},
    {"op": "create", "id": "M_BLUE", "kind": "Material", "props": {"name": "blue_panel", "base_color": "#2255cc"}},
    {"op": "create", "id": "M_GREEN", "kind": "Material", "props": {"name": "green_ext", "base_color": "#22aa44"}},
    {"op": "create", "id": "M_GREY", "kind": "Material", "props": {"name": "concrete", "base_color": "#aaaaaa"}},
    {"op": "create", "id": "WT_RED", "kind": "WallType", "props": {"layer_thickness": [0.25], "layer_material": [ref("M_RED")], "layer_role": ["core"]}},
    {"op": "create", "id": "WT_BLUE", "kind": "WallType", "props": {"layer_thickness": [0.25], "layer_material": [ref("M_BLUE")], "layer_role": ["core"]}},
    {"op": "create", "id": "WT_GREEN", "kind": "WallType", "props": {"layer_thickness": [0.25], "layer_material": [ref("M_GREEN")], "layer_role": ["core"]}},
    {"op": "create", "id": "WT_GREY", "kind": "WallType", "props": {"layer_thickness": [0.25], "layer_material": [ref("M_GREY")], "layer_role": ["core"]}},
    # Always-present base wall
    {"op": "create", "id": "W_BASE", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_GREY"), "x1": 0.0, "y1": 0.0, "x2": 6.0, "y2": 0.0, "height": 3.0,
    }},
    # Demolished in Renovation
    {"op": "create", "id": "W_DEMO", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_RED"), "x1": 0.0, "y1": 2.0, "x2": 4.0, "y2": 2.0, "height": 3.0,
        "phase_created": ref("P_EX"), "phase_demolished": ref("P_RENO"),
    }},
    # Clashes with W_DEMO only in Existing!
    {"op": "create", "id": "C_DEMO_CLASH", "kind": "Column", "props": {
        "x": 2.0, "y": 2.0, "base": ref("L0"), "top": ref("L1"), "section_b": 0.6, "section_h": 0.6,
        "phase_created": ref("P_EX"),
    }},
    # Added in Extension
    {"op": "create", "id": "W_EXT", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_GREEN"), "x1": 6.0, "y1": 0.0, "x2": 10.0, "y2": 0.0, "height": 3.0,
        "phase_created": ref("P_EXT"),
    }},
    # Competing design options
    {"op": "create", "id": "W_OPTA", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_RED"), "x1": 0.0, "y1": 4.5, "x2": 5.0, "y2": 4.5, "height": 3.0,
        "design_option": ref("OptA"),
    }},
    {"op": "create", "id": "W_OPTB", "kind": "Wall", "props": {
        "level": ref("L0"), "type": ref("WT_BLUE"), "x1": 0.0, "y1": 6.5, "x2": 5.0, "y2": 6.5, "height": 3.0,
        "design_option": ref("OptB"),
    }},
])

# Clash under Existing fails (exit 1); Renovation & Extension pass (exit 0).
c_ex = json.loads(run_bim("clash", p_phase, "--phase", "Existing", "--json", expect_codes=(1,)).stdout)
assert any({"W_DEMO", "C_DEMO_CLASH"} == {h["a"], h["b"]} for h in c_ex["hard"]), c_ex
run_bim("clash", p_phase, "--phase", "Renovation", "--json", expect_codes=(0,))
run_bim("clash", p_phase, "--phase", "Extension", "--json", expect_codes=(0,))

# SVG export reflects phase filtering.
svg_ex = os.path.join(tmp, "plan_ex.svg")
svg_reno = os.path.join(tmp, "plan_reno.svg")
run_bim("export", p_phase, "--format", "svg", "--view", "plan:L0@1.2", "--phase", "Existing", "--out", svg_ex)
run_bim("export", p_phase, "--format", "svg", "--view", "plan:L0@1.2", "--phase", "Renovation", "--out", svg_reno)
assert "W_DEMO" in open(svg_ex).read(), "W_DEMO missing in Existing SVG"
assert "W_DEMO" not in open(svg_reno).read(), "W_DEMO unexpectedly present in Renovation SVG"

# Validate with --phase / --option succeeds cleanly.
run_bim("validate", p_phase, "--phase", "Extension", "--option", "OptB", "--json", expect_codes=(0,))

# Render pixel diff checks across phases and design options.
cam = ["--eye", "12.0,-8.0,11.0", "--target", "4.0,3.5,1.5", "--size", "320x240", "--quality", "interactive"]
r_ex = os.path.join(tmp, "r_ex.png")
r_reno = os.path.join(tmp, "r_reno.png")
r_ext = os.path.join(tmp, "r_ext.png")
r_opta = os.path.join(tmp, "r_opta.png")
r_optb = os.path.join(tmp, "r_optb.png")
run_bim("render", p_phase, *cam, "--phase", "Existing", "--out", r_ex)
run_bim("render", p_phase, *cam, "--phase", "Renovation", "--out", r_reno)
run_bim("render", p_phase, *cam, "--phase", "Extension", "--out", r_ext)
run_bim("render", p_phase, *cam, "--option", "OptA", "--out", r_opta)
run_bim("render", p_phase, *cam, "--option", "OptB", "--out", r_optb)

d_ex_reno = diff_fraction(r_ex, r_reno)
d_reno_ext = diff_fraction(r_reno, r_ext)
d_opta_optb = diff_fraction(r_opta, r_optb)
assert d_ex_reno > 0.01, f"Existing vs Renovation pixels barely differ: {d_ex_reno:.4f}"
assert d_reno_ext > 0.01, f"Renovation vs Extension pixels barely differ: {d_reno_ext:.4f}"
assert d_opta_optb > 0.01, f"OptA vs OptB pixels barely differ: {d_opta_optb:.4f}"
print(f"  [ok] Phase/DesignOption render diffs: ex/reno={d_ex_reno:.3%}, reno/ext={d_reno_ext:.3%}, optA/optB={d_opta_optb:.3%}")
PY

echo "[4/4] All T22.3 checks passed."
