#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

cargo build --manifest-path "$ROOT/Cargo.toml" -p bim-cli --bin bim >/dev/null

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

BIM="$TMP/bim"
cp "$CARGO_TARGET_DIR/debug/bim" "$BIM"
chmod +x "$BIM"

python3 - "$BIM" "$ROOT" "$TMP" <<'PY'
import json
import math
import os
import shutil
import subprocess
import sys

bim, root, tmp = sys.argv[1], sys.argv[2], sys.argv[3]

def run(args, expect=0):
    proc = subprocess.run([bim, *args], capture_output=True, text=True)
    if proc.returncode != expect:
        raise AssertionError(
            f"cmd {args} exited {proc.returncode}, expected {expect}\nstdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return proc

def make_project(name, ops):
    d = os.path.join(tmp, name)
    run(["init", d])
    op_file = os.path.join(tmp, f"{name}.json")
    with open(op_file, "w") as f:
        json.dump({"schema": 4, "ops": ops}, f)
    run(["apply", d, op_file])
    return d

def r(eid): return {"ref": eid}

# 1. Registry / plugin list includes all 6 built-in engines sorted.
empty = make_project("empty", [])
pl = json.loads(run(["plugin", "list", empty, "--json"]).stdout)
assert pl["trades"] == ["arch", "carbon", "cost_schedule", "energy", "mep", "struct"], pl["trades"]
print("[1/6] Registry wiring: all 6 built-in trades sorted OK")

# 2. Energy engine: closed-form thermal bridges + true_north_angle solar sensitivity.
def box_house_ops(true_north_angle, south_win=False, north_win=False):
    ops = [
        {"op": "create", "id": "SITE", "kind": "Site", "props": {"name": "London", "latitude": 51.5, "longitude": -0.1, "true_north_angle": true_north_angle}},
        {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
        {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0}},
        {"op": "create", "id": "MW", "kind": "Material", "props": {"name": "WallMat", "conductivity": 0.05, "density": 800.0, "solar_absorptance": 0.5}},
        {"op": "create", "id": "MS", "kind": "Material", "props": {"name": "SlabMat", "conductivity": 0.10, "density": 1200.0}},
        {"op": "create", "id": "MR", "kind": "Material", "props": {"name": "RoofMat", "conductivity": 0.04, "density": 100.0}},
        {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.20], "layer_material": [r("MW")], "layer_role": ["core"]}},
        {"op": "create", "id": "WS", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 0, "y1": 0, "x2": 10, "y2": 0, "height": 3.0}},
        {"op": "create", "id": "WE", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 10, "y1": 0, "x2": 10, "y2": 6, "height": 3.0}},
        {"op": "create", "id": "WN", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 10, "y1": 6, "x2": 0, "y2": 6, "height": 3.0}},
        {"op": "create", "id": "WW", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 0, "y1": 6, "x2": 0, "y2": 0, "height": 3.0}},
        {"op": "create", "id": "SG", "kind": "Slab", "props": {"level": r("L0"), "material": r("MS"), "thickness": 0.20, "boundary": [0, 0, 10, 0, 10, 6, 0, 6]}},
        {"op": "create", "id": "RF", "kind": "Roof", "props": {"level": r("L1"), "material": r("MR"), "fascia_depth": 0.0}},
        {"op": "create", "id": "RP", "kind": "RoofPlane", "props": {"roof": r("RF"), "thickness": 0.20, "slope": 0.0, "angle": 0.0, "boundary": [0, 0, 10, 0, 10, 6, 0, 6]}},
    ]
    if south_win:
        ops.append({"op": "create", "id": "WIN_S", "kind": "Opening", "props": {"host": r("WS"), "kind": "window", "offset": 2.0, "sill": 0.9, "width": 4.0, "height": 1.5}})
    if north_win:
        ops.append({"op": "create", "id": "WIN_N", "kind": "Opening", "props": {"host": r("WN"), "kind": "window", "offset": 2.0, "sill": 0.9, "width": 4.0, "height": 1.5}})
    return ops

e_closed = json.loads(run(["solve", make_project("e_closed", box_house_ops(0.0)), "--trade", "energy", "--json"]).stdout)
for k in ("heating_kwh_m2", "cooling_kwh_m2", "peak_heating_w", "peak_cooling_w", "solar_gain_kwh", "thermal_bridges_w_k", "zones"):
    assert k in e_closed, f"missing energy key {k}"
# slab-wall 32m * 0.08 + roof-wall 32m * 0.06 + 4 corners * 3m * 0.05 = 5.08 W/K
assert abs(e_closed["thermal_bridges_w_k"] - 5.08) < 1e-6, e_closed["thermal_bridges_w_k"]
assert len(e_closed["zones"]) == 1

e_south = json.loads(run(["solve", make_project("e_south", box_house_ops(0.0, south_win=True)), "--trade", "energy", "--json"]).stdout)
e_rot = json.loads(run(["solve", make_project("e_rot", box_house_ops(math.pi, south_win=True)), "--trade", "energy", "--json"]).stdout)
e_north = json.loads(run(["solve", make_project("e_north", box_house_ops(0.0, north_win=True)), "--trade", "energy", "--json"]).stdout)
assert e_south["solar_gain_kwh"] > e_north["solar_gain_kwh"] * 1.5, (e_south["solar_gain_kwh"], e_north["solar_gain_kwh"])
assert abs(e_rot["solar_gain_kwh"] - e_north["solar_gain_kwh"]) < 1.0, (e_rot["solar_gain_kwh"], e_north["solar_gain_kwh"])
assert e_south["heating_kwh_m2"] < e_rot["heating_kwh_m2"]
print("[2/6] Energy engine: thermal bridges, closed-form schema & true_north solar sensitivity OK")

# 3. Carbon engine: exact A1-A3 mass, kgco2e, and by_discipline breakdown.
carb_ops = [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0}},
    {"op": "create", "id": "MC", "kind": "Material", "props": {"name": "Concrete", "density": 2400.0, "embodied_carbon": 0.15}},
    {"op": "create", "id": "MS", "kind": "Material", "props": {"name": "Steel", "density": 7850.0, "embodied_carbon": 1.80}},
    {"op": "create", "id": "S1", "kind": "Slab", "props": {"level": r("L0"), "material": r("MC"), "thickness": 0.2, "boundary": [0, 0, 5, 0, 5, 4, 0, 4]}},
    {"op": "create", "id": "C1", "kind": "Column", "props": {"x": 0, "y": 0, "base": r("L0"), "top": r("L1"), "section_b": 0.2, "section_h": 0.2, "material": r("MS")}},
]
c_out = json.loads(run(["solve", make_project("carb", carb_ops), "--trade", "carbon", "--json"]).stdout)
assert abs(c_out["by_discipline"]["arch"] - 1440.0) < 1e-6, c_out
assert abs(c_out["by_discipline"]["struct"] - 1695.6) < 1e-6, c_out
assert abs(c_out["total_kgco2e"] - 3135.6) < 1e-6, c_out
assert abs(c_out["kgco2e_per_m2"] - 3135.6 / 20.0) < 1e-6, c_out
print("[3/6] Carbon engine: exact A1-A3 mass, kgco2e & discipline breakdown OK")

# 4. Cost & Schedule engine: 5D BOQ cost + 4D CPM multi-branch DAG + cycle rejection.
cs_ops = [
    {"op": "create", "id": "PH1", "kind": "Phase", "props": {"name": "Substructure", "order": 1}},
    {"op": "create", "id": "PH2", "kind": "Phase", "props": {"name": "Superstructure", "order": 2}},
    {"op": "create", "id": "T1", "kind": "ScheduleTask", "props": {"wbs": "1.0", "name": "Excavate", "start_day": 0, "duration_days": 5}},
    {"op": "create", "id": "T2A", "kind": "ScheduleTask", "props": {"wbs": "2.1", "name": "Frame", "start_day": 0, "duration_days": 10, "predecessors": [r("T1")]}},
    {"op": "create", "id": "T2B", "kind": "ScheduleTask", "props": {"wbs": "2.2", "name": "Prep", "start_day": 0, "duration_days": 3, "predecessors": [r("T1")]}},
    {"op": "create", "id": "T3", "kind": "ScheduleTask", "props": {"wbs": "3.0", "name": "Finish", "start_day": 0, "duration_days": 4, "predecessors": [r("T2A"), r("T2B")]}},
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
    {"op": "create", "id": "MC", "kind": "Material", "props": {"name": "Concrete", "cost_rate": 120.0}},
    {"op": "create", "id": "S1", "kind": "Slab", "props": {"level": r("L0"), "material": r("MC"), "thickness": 0.2, "boundary": [0, 0, 5, 0, 5, 4, 0, 4], "wbs_task": r("T1"), "phase_created": r("PH1")}},
]
cs_out = json.loads(run(["solve", make_project("cs", cs_ops), "--trade", "cost_schedule", "--json"]).stdout)
assert cs_out["duration_days"] == 19.0, cs_out
assert cs_out["critical_path"] == ["T1", "T2A", "T3"], cs_out
assert abs(cs_out["total_cost"] - 480.0) < 1e-6, cs_out
tasks_by_id = {t["id"]: t for t in cs_out["tasks"]}
assert tasks_by_id["T1"]["is_critical"] and tasks_by_id["T2A"]["is_critical"] and tasks_by_id["T3"]["is_critical"]
assert not tasks_by_id["T2B"]["is_critical"]
assert abs(tasks_by_id["T1"]["cost"] - 480.0) < 1e-6

cyc_ops = [
    {"op": "create", "id": "A", "kind": "ScheduleTask", "props": {"wbs": "1", "name": "A", "start_day": 0, "duration_days": 2, "predecessors": [r("B")]}},
    {"op": "create", "id": "B", "kind": "ScheduleTask", "props": {"wbs": "2", "name": "B", "start_day": 0, "duration_days": 3, "predecessors": [r("A")]}},
]
run(["solve", make_project("cs_cyc", cyc_ops), "--trade", "cost_schedule", "--json"], expect=2)
print("[4/6] Cost & Schedule engine: 5D BOQ cost, 4D CPM & cycle error exit 2 OK")

# 5. All 7 new declarative code checks (both pass and violation cases).
def write_pack(name, rules):
    p = os.path.join(tmp, f"{name}.json")
    with open(p, "w") as f:
        json.dump({"pack": name, "rules": rules}, f)
    return p

def room_base():
    return [
        {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
        {"op": "create", "id": "M", "kind": "Material", "props": {"name": "M", "density": 2400.0, "conductivity": 0.05, "embodied_carbon": 0.15}},
        {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [r("M")], "layer_role": ["core"]}},
    ]

def wall(wid, x1, y1, x2, y2, **extra):
    p = {"level": r("L0"), "type": r("WT"), "x1": x1, "y1": y1, "x2": x2, "y2": y2, "height": 3.0}
    p.update(extra)
    return {"op": "create", "id": wid, "kind": "Wall", "props": p}

# 5a. navigable_egress_max
ne_d = make_project("ne", room_base() + [
    wall("WS", 0, 0, 8, 0), wall("WE", 8, 0, 8, 4), wall("WN", 8, 4, 0, 4), wall("WW", 0, 4, 0, 0), wall("WM", 4, 0, 4, 4),
    {"op": "create", "id": "DI", "kind": "Opening", "props": {"host": r("WM"), "kind": "door", "offset": 1.5, "width": 1.0, "height": 2.1, "sill": 0}},
    {"op": "create", "id": "DE", "kind": "Opening", "props": {"host": r("WS"), "kind": "door", "offset": 5.5, "width": 1.0, "height": 2.1, "sill": 0}},
    {"op": "create", "id": "SA", "kind": "Space", "props": {"level": r("L0"), "x": 2, "y": 2, "name": "A"}},
])
p_ne_fail = write_pack("ne_fail", [{"id": "NE", "applies_to": "Space", "check": "navigable_egress_max", "limit": 6.0}])
p_ne_pass = write_pack("ne_pass", [{"id": "NE", "applies_to": "Space", "check": "navigable_egress_max", "limit": 20.0}])
assert len(json.loads(run(["validate", ne_d, "--standard", p_ne_fail, "--json"], expect=1).stdout)["violations"]) == 1
assert len(json.loads(run(["validate", ne_d, "--standard", p_ne_pass, "--json"], expect=0).stdout)["violations"]) == 0

# 5b. turning_circle_min
tc_d = make_project("tc", room_base() + [
    wall("W1", 0, 0, 4, 0), wall("W2", 4, 0, 4, 4), wall("W3", 4, 4, 0, 4), wall("W4", 0, 4, 0, 0),
    {"op": "create", "id": "SP", "kind": "Space", "props": {"level": r("L0"), "x": 2, "y": 2, "name": "R"}},
    {"op": "create", "id": "TBL", "kind": "Furniture", "props": {"level": r("L0"), "x": 2, "y": 2, "angle": 0, "size": [1.4, 1.4, 0.75]}},
])
p_tc_fail = write_pack("tc_fail", [{"id": "TC", "applies_to": "Space", "check": "turning_circle_min", "limit": 1.5}])
p_tc_pass = write_pack("tc_pass", [{"id": "TC", "applies_to": "Space", "check": "turning_circle_min", "limit": 1.0}])
assert len(json.loads(run(["validate", tc_d, "--standard", p_tc_fail, "--json"], expect=1).stdout)["violations"]) == 1
assert len(json.loads(run(["validate", tc_d, "--standard", p_tc_pass, "--json"], expect=0).stdout)["violations"]) == 0

# 5c. fire_compartment_integrity
fc_fail_d = make_project("fc_fail", room_base() + [
    wall("W1", 0, 0, 5, 0, fire_rating="REI60"), wall("W2", 5, 0, 5, 4), wall("W3", 5, 4, 0, 4), wall("W4", 0, 4, 0, 0),
    {"op": "create", "id": "SP", "kind": "Space", "props": {"level": r("L0"), "x": 2.5, "y": 2, "name": "R"}},
    {"op": "create", "id": "D1", "kind": "Opening", "props": {"host": r("W1"), "kind": "door", "offset": 1.0, "width": 0.9, "height": 2.1, "sill": 0}},
])
fc_pass_d = make_project("fc_pass", room_base() + [
    wall("W1", 0, 0, 5, 0, fire_rating="REI60"), wall("W2", 5, 0, 5, 4), wall("W3", 5, 4, 0, 4), wall("W4", 0, 4, 0, 0),
    {"op": "create", "id": "SP", "kind": "Space", "props": {"level": r("L0"), "x": 2.5, "y": 2, "name": "R"}},
    {"op": "create", "id": "D1", "kind": "Opening", "props": {"host": r("W1"), "kind": "door", "offset": 1.0, "width": 0.9, "height": 2.1, "sill": 0, "fire_rating": "FD60"}},
])
p_fc = write_pack("fc", [{"id": "FW", "applies_to": "Wall", "check": "fire_compartment_integrity", "limit": 1.0}, {"id": "FS", "applies_to": "Space", "check": "fire_compartment_integrity", "limit": 1.0}])
assert len(json.loads(run(["validate", fc_fail_d, "--standard", p_fc, "--json"], expect=1).stdout)["violations"]) == 2
assert len(json.loads(run(["validate", fc_pass_d, "--standard", p_fc, "--json"], expect=0).stdout)["violations"]) == 0

# 5d. punching_shear_max
ps_ops = [
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0}},
    {"op": "create", "id": "MC", "kind": "Material", "props": {"name": "C30", "density": 2400.0, "E": 30e9, "G": 12.5e9, "fy": 30e6, "fc": 30e6}},
    {"op": "create", "id": "SL", "kind": "Slab", "props": {"level": r("L1"), "material": r("MC"), "thickness": 0.12, "boundary": [0, 0, 6, 0, 6, 6, 0, 6]}},
    {"op": "create", "id": "C1", "kind": "Column", "props": {"x": 3.0, "y": 3.0, "base": r("L0"), "top": r("L1"), "section_b": 0.25, "section_h": 0.25, "material": r("MC")}},
    {"op": "create", "id": "AL", "kind": "AreaLoad", "props": {"host": r("SL"), "pressure": 40000.0, "case": "DEAD"}},
    {"op": "create", "id": "SUP", "kind": "Support", "props": {"x": 3.0, "y": 3.0, "z": 0.0, "ux": True, "uy": True, "uz": True, "rx": True, "ry": True, "rz": True}},
]
ps_d = make_project("ps", ps_ops)
ps_struct = json.loads(run(["solve", ps_d, "--trade", "struct", "--json"]).stdout)
assert len(ps_struct["punching_shear"]) >= 1, ps_struct
ps_u = ps_struct["punching_shear"][0]["utilization"]
p_ps_fail = write_pack("ps_fail", [{"id": "PS", "applies_to": "Slab", "check": "punching_shear_max", "limit": ps_u * 0.5}])
p_ps_pass = write_pack("ps_pass", [{"id": "PS", "applies_to": "Slab", "check": "punching_shear_max", "limit": ps_u * 2.0}])
assert len(json.loads(run(["validate", ps_d, "--standard", p_ps_fail, "--json"], expect=1).stdout)["violations"]) == 1
assert len(json.loads(run(["validate", ps_d, "--standard", p_ps_pass, "--json"], expect=0).stdout)["violations"]) == 0

# 5e. drainage_slope_min
dr_d = make_project("dr", [
    {"op": "create", "id": "DR", "kind": "MepSystem", "props": {"name": "DR", "service": "drainage", "medium": "water", "density": 1000.0, "viscosity": 0.001}},
    {"op": "create", "id": "P1", "kind": "Port", "props": {"system": r("DR"), "x": 0, "y": 0, "z": 1.0, "kind": "source", "pressure": 101325.0}},
    {"op": "create", "id": "P2", "kind": "Port", "props": {"system": r("DR"), "x": 10, "y": 0, "z": 1.0, "kind": "sink", "flow": 0.001}},
    {"op": "create", "id": "P3", "kind": "Port", "props": {"system": r("DR"), "x": 0.5, "y": 0, "z": 0.09375, "kind": "sink", "flow": 0.001}},
    {"op": "create", "id": "S_FLAT", "kind": "Segment", "props": {"from": r("P1"), "to": r("P2"), "service": "drainage", "shape": "round", "diameter": 0.1, "roughness": 0.00015}},
    {"op": "create", "id": "S_OK", "kind": "Segment", "props": {"from": r("P1"), "to": r("P3"), "service": "drainage", "shape": "round", "diameter": 0.1, "roughness": 0.00015, "invert_start": 0.1, "invert_end": 0.09375}},
])
p_dr = write_pack("dr", [{"id": "DS", "applies_to": "Segment", "where": {"service": "drainage"}, "check": "drainage_slope_min", "limit": 0.0125}])
dr_v = json.loads(run(["validate", dr_d, "--standard", p_dr, "--json"], expect=1).stdout)["violations"]
assert [v["entity"] for v in dr_v] == ["S_FLAT"], dr_v

# 5f & 5g. embodied_carbon_max & heating_demand_max
perf_d = make_project("perf", room_base() + [
    {"op": "create", "id": "SITE", "kind": "Site", "props": {"name": "Site", "latitude": 51.5, "longitude": -0.1}},
    {"op": "create", "id": "SL", "kind": "Slab", "props": {"level": r("L0"), "material": r("M"), "thickness": 0.2, "boundary": [0, 0, 5, 0, 5, 4, 0, 4]}},
    wall("W1", 0, 0, 5, 0), wall("W2", 5, 0, 5, 4), wall("W3", 5, 4, 0, 4), wall("W4", 0, 4, 0, 0),
])
p_perf_fail = write_pack("perf_fail", [
    {"id": "EC", "applies_to": "Site", "check": "embodied_carbon_max", "limit": 10.0},
    {"id": "HD", "applies_to": "Site", "check": "heating_demand_max", "limit": 1.0},
])
p_perf_pass = write_pack("perf_pass", [
    {"id": "EC", "applies_to": "Site", "check": "embodied_carbon_max", "limit": 5000.0},
    {"id": "HD", "applies_to": "Site", "check": "heating_demand_max", "limit": 5000.0},
])
assert len(json.loads(run(["validate", perf_d, "--standard", p_perf_fail, "--json"], expect=1).stdout)["violations"]) == 2
assert len(json.loads(run(["validate", perf_d, "--standard", p_perf_pass, "--json"], expect=0).stdout)["violations"]) == 0
print("[5/6] All 7 new declarative code checks (pass + violation) OK")

# 6. Oakridge House v4 integration check.
oak = os.path.join(root, "examples", "oakridge-house")
oe = json.loads(run(["solve", oak, "--trade", "energy", "--json"]).stdout)
oc = json.loads(run(["solve", oak, "--trade", "carbon", "--json"]).stdout)
ocs = json.loads(run(["solve", oak, "--trade", "cost_schedule", "--json"]).stdout)
assert oe["heating_kwh_m2"] > 0 and oe["solar_gain_kwh"] > 0 and len(oe["zones"]) == 11, oe
assert len(oc["by_material"]) > 0, oc
assert "total_cost" in ocs and "critical_path" in ocs, ocs

# Eurocode passes with 0 violations directly on Oakridge House v4.
run(["validate", oak, "--standard", "eurocode", "--json"], expect=0)

# Re-routing MEP_DRAIN on a temporary copy fixes the pre-T25.1 uphill drainage segment:
# both ibc and uk-regs then pass with 0 violations!
oak_tmp = os.path.join(tmp, "oak_copy")
shutil.copytree(oak, oak_tmp)
run(["route", oak_tmp, "--system", "MEP_DRAIN", "--chase", "7.40,1.95", "--json"], expect=0)
run(["validate", oak_tmp, "--standard", "ibc", "--json"], expect=0)
run(["validate", oak_tmp, "--standard", "uk-regs", "--json"], expect=0)

# Check accessibility: only SP_LANDING triggers turning_circle_min due to SLAB_OPEN_STAIR void.
acc_res = json.loads(run(["validate", oak, "--standard", "accessibility", "--json"], expect=1).stdout)
assert [v["entity"] for v in acc_res["violations"]] == ["SP_LANDING"], acc_res
print("[6/6] Oakridge House v4 engines + shipped packs verified (note: pre-existing MEP_DRAIN_seg_0 & SP_LANDING/SLAB_OPEN_STAIR reported) OK")
PY
