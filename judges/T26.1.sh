#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

PY="$ROOT/.oracles/py/bin/python"
if [ ! -x "$PY" ]; then
  echo "FAIL: missing python oracle venv at $PY" >&2
  exit 1
fi

cargo build --manifest-path "$ROOT/Cargo.toml" -p bim-cli --bin bim >/dev/null

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# Snapshot binary so concurrent builds sharing CARGO_TARGET_DIR cannot disturb execution.
BIM="$TMP/bim"
cp "$CARGO_TARGET_DIR/debug/bim" "$BIM"
chmod +x "$BIM"

"$PY" - "$BIM" "$ROOT" "$TMP" <<'PY'
import json
import logging
import math
import os
import struct
import subprocess
import sys
import xml.etree.ElementTree as ET
import zipfile
import zlib

import ifcopenshell
import ifcopenshell.validate
import xmlschema

bim, root, tmp = sys.argv[1], sys.argv[2], sys.argv[3]

def run(args, expect=0):
    proc = subprocess.run([bim, *args], capture_output=True, text=True)
    if proc.returncode != expect:
        raise AssertionError(
            f"cmd {args} exited {proc.returncode}, expected {expect}\nstdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return proc

def r(eid): return {"ref": eid}

def make_project(name, ops):
    d = os.path.join(tmp, name)
    run(["init", d])
    op_file = os.path.join(tmp, f"{name}.json")
    with open(op_file, "w") as f:
        json.dump({"schema": 4, "ops": ops}, f)
    run(["apply", d, op_file])
    return d

def show(d, eid):
    return json.loads(run(["show", d, eid, "--json"]).stdout)

# Build rich parametric schema-4 model covering every T26.1 feature.
ops = [
    {
        "op": "create", "id": "SITE", "kind": "Site",
        "props": {
            "name": "London Campus",
            "ground_elevation": 12.5,
            "true_north_angle": 0.3,
            "display_units": "mm",
            "crs": "EPSG:27700",
            "survey_point": [530000.0, 180000.0, 12.5],
            "project_base_point": [0.0, 0.0, 0.0, 0.25],
            "latitude": 51.5074,
            "longitude": -0.1278,
            "earth_depth": 1.5,
            "terrain_vertices": [-2, -2, 12.0, 12, -2, 12.0, 12, 10, 12.8, -2, 10, 12.4],
            "terrain_triangles": [0, 1, 2, 0, 2, 3],
        },
    },
    {
        "op": "create", "id": "GP1", "kind": "GradingPad",
        "props": {
            "site": r("SITE"),
            "elevation": 12.5,
            "boundary": [0, 0, 6, 0, 6, 4, 0, 4],
            "batter_slope": 2.0,
        },
    },
    {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground"}},
    {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.2, "name": "RoofLevel"}},
    {
        "op": "create", "id": "M_EXT", "kind": "Material",
        "props": {
            "name": "FacingBrick",
            "density": 1800.0,
            "conductivity": 0.77,
            "embodied_carbon": 0.24,
            "cost_rate": 145.0,
            "acoustic_rw": 48.0,
            "solar_absorptance": 0.68,
            "shgc": 0.0,
            "join_priority": 750.0,
            "texture": "brick",
            "texture_scale": 1.2,
            "hatch_pattern": "brick",
            "cut_color": "#884433",
            "roughness": 0.85,
            "metallic": 0.0,
            "transmission": 0.0,
            "base_color": "#994c38",
        },
    },
    {
        "op": "create", "id": "M_CORE", "kind": "Material",
        "props": {
            "name": "Blockwork",
            "density": 1400.0,
            "conductivity": 0.15,
            "embodied_carbon": 0.11,
            "cost_rate": 95.0,
            "acoustic_rw": 44.0,
            "join_priority": 500.0,
            "base_color": "#b0b0a8",
        },
    },
    {
        "op": "create", "id": "M_GLASS", "kind": "Material",
        "props": {
            "name": "TripleGlazing",
            "conductivity": 0.03,
            "shgc": 0.42,
            "transmission": 0.75,
            "roughness": 0.08,
            "base_color": "#cde8f0",
        },
    },
    {
        "op": "create", "id": "M_SLAB", "kind": "Material",
        "props": {"name": "ConcreteC30", "density": 2400.0, "conductivity": 1.4, "embodied_carbon": 0.15, "cost_rate": 180.0},
    },
    {
        "op": "create", "id": "M_ROOF", "kind": "Material",
        "props": {"name": "ZincRoof", "density": 7100.0, "conductivity": 0.04, "solar_absorptance": 0.55},
    },
    {
        "op": "create", "id": "WT", "kind": "WallType",
        "props": {
            "layer_thickness": [0.10, 0.20],
            "layer_material": [r("M_EXT"), r("M_CORE")],
            "layer_role": ["cladding", "core"],
        },
    },
    {"op": "create", "id": "G_A", "kind": "Grid", "props": {"label": "A", "x1": 0, "y1": -1, "x2": 0, "y2": 6}},
    # Closed room walls (6m x 4m x 3.2m)
    {"op": "create", "id": "W_S", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3.0, "fire_rating": "REI60", "grid_a": r("G_A")}},
    {"op": "create", "id": "W_E", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 6, "y1": 0, "x2": 6, "y2": 4, "height": 3.0}},
    {"op": "create", "id": "W_N", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 6, "y1": 4, "x2": 0, "y2": 4, "height": 3.0}},
    {"op": "create", "id": "W_W", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 0, "y1": 4, "x2": 0, "y2": 0, "height": 3.0}},
    # Curved, slanted, and piecewise top_profile walls
    {"op": "create", "id": "W_ARC", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 0, "y1": 6, "x2": 5, "y2": 6, "height": 2.8, "arc_bulge": 0.45}},
    {"op": "create", "id": "W_SLANT", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 8, "y1": 0, "x2": 12, "y2": 0, "height": 2.8, "slant_angle": 0.12}},
    {"op": "create", "id": "W_PROF", "kind": "Wall", "props": {"level": r("L0"), "type": r("WT"), "x1": 8, "y1": 2, "x2": 12, "y2": 2, "height": 3.0, "top_profile": [0.0, 2.5, 0.5, 3.8, 1.0, 2.5]}},
    # Openings
    {"op": "create", "id": "D1", "kind": "Opening", "props": {"host": r("W_S"), "kind": "door", "tag": "D01", "offset": 0.8, "sill": 0.0, "width": 0.9, "height": 2.1, "swing": "left_in", "fire_rating": "EI30"}},
    {"op": "create", "id": "WIN1", "kind": "Opening", "props": {"host": r("W_S"), "kind": "window", "tag": "W01", "offset": 3.0, "sill": 0.9, "width": 1.6, "height": 1.2, "glass_material": r("M_GLASS")}},
    {"op": "create", "id": "SP1", "kind": "Space", "props": {"level": r("L0"), "x": 3.0, "y": 2.0, "name": "Studio"}},
    # Ground slab + sloped/stepped slab
    {"op": "create", "id": "S_GND", "kind": "Slab", "props": {"level": r("L0"), "boundary": [0, 0, 6, 0, 6, 4, 0, 4], "thickness": 0.2, "material": r("M_SLAB")}},
    {"op": "create", "id": "S_SLOPE", "kind": "Slab", "props": {"level": r("L1"), "boundary": [0, 0, 6, 0, 6, 4, 0, 4], "thickness": 0.2, "slope": 0.05, "slope_angle": 0.4, "vertex_z_offsets": [0.0, 0.1, 0.2, 0.05], "material": r("M_SLAB"), "fire_rating": "REI90"}},
    {"op": "create", "id": "SO1", "kind": "SlabOpening", "props": {"host": r("S_SLOPE"), "boundary": [1.0, 1.0, 2.0, 1.0, 2.0, 2.0, 1.0, 2.0]}},
    # Barrel roof + RoofOpening
    {"op": "create", "id": "RF1", "kind": "Roof", "props": {"level": r("L1"), "material": r("M_ROOF"), "fascia_depth": 0.0}},
    {"op": "create", "id": "RP1", "kind": "RoofPlane", "props": {"roof": r("RF1"), "boundary": [0, 0, 6, 0, 6, 4, 0, 4], "slope": 0.25, "angle": 0.0, "thickness": 0.18, "eave_elevation": 0.2, "anchor_edge": 0, "vault_radius": 4.5}},
    {"op": "create", "id": "RO1", "kind": "RoofOpening", "props": {"host": r("RP1"), "boundary": [3.5, 1.2, 4.5, 1.2, 4.5, 2.2, 3.5, 2.2]}},
    # Chimney
    {"op": "create", "id": "CH1", "kind": "Chimney", "props": {"level": r("L0"), "top": r("L1"), "x": 5.5, "y": 3.5, "width": 0.6, "depth": 0.6, "coping_overhang": 0.06, "flue_count": 2, "flashing": True, "material": r("M_EXT"), "coping_material": r("M_SLAB")}},
    # MEP Drainage + Electrical Panelboard + Circuit
    {"op": "create", "id": "SYS_D", "kind": "MepSystem", "props": {"name": "Drainage", "service": "drainage", "medium": "water", "density": 998.0, "viscosity": 0.001}},
    {"op": "create", "id": "P1", "kind": "Port", "props": {"system": r("SYS_D"), "x": 1.0, "y": 1.0, "z": 0.5, "kind": "source", "flow": 0.001, "pressure": 100000.0}},
    {"op": "create", "id": "P2", "kind": "Port", "props": {"system": r("SYS_D"), "x": 5.0, "y": 1.0, "z": 0.34, "kind": "sink", "flow": 0.001}},
    {"op": "create", "id": "SEG1", "kind": "Segment", "props": {"from": r("P1"), "to": r("P2"), "shape": "round", "diameter": 0.1, "waypoints": [3.0, 1.0, 0.42], "slope": 0.02, "invert_start": 0.5, "invert_end": 0.34, "fittings": ["elbow_90_lr", "tee_branch"], "roughness": 0.000015, "service": "drainage"}},
    {"op": "create", "id": "SYS_E", "kind": "MepSystem", "props": {"name": "Power", "service": "electrical", "medium": "electricity"}},
    {"op": "create", "id": "PB1", "kind": "Panelboard", "props": {"system": r("SYS_E"), "level": r("L0"), "x": 0.5, "y": 0.5, "z": 1.5, "voltage": 230.0, "max_amps": 100.0, "demand_factor": 0.8, "phases": 1, "circuit_breaker_amps": 32.0}},
    {"op": "create", "id": "EP1", "kind": "Port", "props": {"system": r("SYS_E"), "x": 4.0, "y": 2.0, "z": 1.5, "kind": "sink"}},
    {"op": "create", "id": "CIR1", "kind": "Circuit", "props": {"panel": r("PB1"), "voltage": 230.0, "loads": [r("EP1")], "load_watts": [1200.0], "conductor_area": 2.5e-6, "resistivity": 1.72e-8, "length": 12.0}},
    # AssemblyDefinition + AssemblyInstance
    {"op": "create", "id": "COL_TPL", "kind": "Column", "props": {"x": 0.0, "y": 0.0, "base": r("L0"), "top": r("L1"), "section_b": 0.25, "section_h": 0.25, "material": r("M_SLAB")}},
    {"op": "create", "id": "ASM_DEF", "kind": "AssemblyDefinition", "props": {"name": "SteelFrame", "members": [r("COL_TPL")]}},
    {"op": "create", "id": "ASM_1", "kind": "AssemblyInstance", "props": {"definition": r("ASM_DEF"), "level": r("L0"), "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 9.0,3.0,0.0,1.0]}},
    # ScheduleTask + predecessor + wbs_task link
    {"op": "create", "id": "T1", "kind": "ScheduleTask", "props": {"wbs": "1.1", "name": "Substructure", "start_day": 0.0, "duration_days": 5.0}},
    {"op": "create", "id": "T2", "kind": "ScheduleTask", "props": {"wbs": "1.2", "name": "Superstructure", "start_day": 5.0, "duration_days": 10.0, "predecessors": [r("T1")]}},
    {"op": "set", "id": "W_S", "key": "wbs_task", "value": r("T1")},
    # SectionMarker + DetailMarker
    {"op": "create", "id": "SM1", "kind": "SectionMarker", "props": {"label": "A", "x1": -1, "y1": 2, "x2": 7, "y2": 2, "direction": "left", "sheet_ref": "A201", "view": "section:-1,2,7,2"}},
    {"op": "create", "id": "DM1", "kind": "DetailMarker", "props": {"label": "D1", "view": "plan:L0@1.2", "x": 0.0, "y": 0.0, "w": 2.0, "h": 2.0, "scale": 10.0, "sheet_ref": "A301"}},
]

src = make_project("src", ops)

# ------------------------------------------------------------------ 1. IFC4X3_ADD2 export & validation
ifc_path = os.path.join(tmp, "model.ifc")
run(["export", src, "--format", "ifc", "--out", ifc_path])
ifc = ifcopenshell.open(ifc_path)
assert ifc.schema_identifier == "IFC4X3_ADD2", f"expected IFC4X3_ADD2, got {ifc.schema_identifier}"
assert tuple(ifc.header.file_schema.schema_identifiers) == ("IFC4X3_ADD2",)

logger = ifcopenshell.validate.json_logger()
ifcopenshell.validate.validate(ifc, logger)
errors = [s for s in logger.statements if s.get("level") == "error"]
if errors:
    raise AssertionError(f"ifcopenshell.validate reported {len(errors)} error(s):\n" + json.dumps(errors[:10], indent=2))

for ent, min_n in [
    ("IfcProjectedCRS", 1),
    ("IfcMapConversion", 1),
    ("IfcWall", 7),
    ("IfcSlab", 3), # S_GND, S_SLOPE, RP1
    ("IfcRoof", 1),
    ("IfcOpeningElement", 3), # D1, WIN1, RO1
    ("IfcChimney", 1),
    ("IfcEarthworksFill", 1),
    ("IfcElectricDistributionBoard", 1),
    ("IfcDistributionCircuit", 1),
    ("IfcElementAssembly", 1),
    ("IfcElementAssemblyType", 1),
    ("IfcTask", 2),
    ("IfcRelSequence", 1),
    ("IfcRelAssignsToProcess", 1),
    ("IfcAnnotation", 2),
    ("IfcPipeSegment", 1),
    ("IfcMaterialProperties", 5),
]:
    found = ifc.by_type(ent)
    assert len(found) >= min_n, f"expected >= {min_n} {ent}, got {len(found)}"

crs = ifc.by_type("IfcProjectedCRS")[0]
assert crs.Name == "EPSG:27700", crs.Name
mc = ifc.by_type("IfcMapConversion")[0]
assert abs(mc.Eastings - 530000.0) < 1e-6 and abs(mc.Northings - 180000.0) < 1e-6 and abs(mc.OrthogonalHeight - 12.5) < 1e-6
roof = ifc.by_type("IfcRoof")[0]
assert roof.PredefinedType == "BARREL_ROOF", roof.PredefinedType
pb = ifc.by_type("IfcElectricDistributionBoard")[0]
cir = ifc.by_type("IfcDistributionCircuit")[0]
grouped_objs = [o for rel in cir.IsGroupedBy for o in rel.RelatedObjects]
assert pb in grouped_objs, "IfcDistributionCircuit must reference IfcElectricDistributionBoard"

# Check sustainability/cost/acoustic/optical/join material psets.
mat_psets = {mp.Material.Name: {p.Name: p.NominalValue.wrappedValue for p in mp.Properties if hasattr(p, "NominalValue")} for mp in ifc.by_type("IfcMaterialProperties")}
fb = mat_psets["FacingBrick"]
for k, expected_v in [
    ("embodied_carbon", 0.24),
    ("cost_rate", 145.0),
    ("acoustic_rw", 48.0),
    ("solar_absorptance", 0.68),
    ("join_priority", 750.0),
    ("texture", "brick"),
    ("texture_scale", 1.2),
    ("hatch_pattern", "brick"),
    ("cut_color", "#884433"),
    ("roughness", 0.85),
    ("base_color", "#994c38"),
]:
    assert k in fb and fb[k] == expected_v, f"FacingBrick.{k}: expected {expected_v}, got {fb.get(k)}"
assert mat_psets["TripleGlazing"]["shgc"] == 0.42
print(f"[1/4] IFC4X3_ADD2 export & ifcopenshell {ifcopenshell.version} validation: ZERO errors OK")

# ------------------------------------------------------------------ 2. ifcJSON & lossless round-trip import
ifcjson_path = os.path.join(tmp, "model.json")
run(["export", src, "--format", "ifcjson", "--out", ifcjson_path])
with open(ifcjson_path) as f:
    ifcjson = json.load(f)
assert ifcjson["schemaIdentifier"] == "IFC4X3_ADD2", ifcjson["schemaIdentifier"]
dst_json = make_project("dst_json", [])
run(["import", dst_json, ifcjson_path])
assert run(["hash", src]).stdout.strip() == run(["hash", dst_json]).stdout.strip()

# Lossless parametric STEP round-trip into a fresh project (passes bim-schema strict validation).
dst_ifc = make_project("dst_ifc", [])
run(["import", dst_ifc, ifc_path])

def rt_prop(eid, key):
    # Entities imported from STEP are keyed by their original ULID or derived seed; find via IFC GlobalId -> ULID.
    src_obj = show(src, eid)
    return src_obj["props"].get(key)

# Match entities by kind + name/label/prop since imported _name is ULID.
dst_dump_path = os.path.join(tmp, "_dump_dst_ifc.json")
run(["export", dst_ifc, "--format", "ifcjson", "--out", dst_dump_path])
with open(dst_dump_path) as f:
    dst_dump_data = json.load(f)["data"]

def dump_by_kind(d, kind):
    res = []
    for o in dst_dump_data:
        ent = o.get("openbimEntity")
        if ent and ent["kind"] == kind:
            rec = dict(ent)
            rec["globalId"] = o.get("globalId")
            res.append(rec)
    return res

rt_site = dump_by_kind(dst_ifc, "Site")[0]["props"]
assert rt_site["crs"] == "EPSG:27700", rt_site
assert rt_site["survey_point"] == [530000.0, 180000.0, 12.5], rt_site
assert rt_site["project_base_point"] == [0.0, 0.0, 0.0, 0.25], rt_site
assert abs(rt_site["latitude"] - 51.5074) < 1e-4, rt_site
assert abs(rt_site["longitude"] - (-0.1278)) < 1e-4, rt_site
assert abs(rt_site["true_north_angle"] - 0.3) < 1e-6, rt_site

rt_walls = dump_by_kind(dst_ifc, "Wall")
assert any(abs(w["props"].get("arc_bulge", 0) - 0.45) < 1e-6 for w in rt_walls), "lost arc_bulge"
assert any(abs(w["props"].get("slant_angle", 0) - 0.12) < 1e-6 for w in rt_walls), "lost slant_angle"
assert any(w["props"].get("top_profile") == [0.0, 2.5, 0.5, 3.8, 1.0, 2.5] for w in rt_walls), "lost top_profile"
assert any(w["props"].get("fire_rating") == "REI60" for w in rt_walls), "lost wall fire_rating"

rt_slabs = dump_by_kind(dst_ifc, "Slab")
assert any(abs(s["props"].get("slope", 0) - 0.05) < 1e-6 and s["props"].get("vertex_z_offsets") == [0.0, 0.1, 0.2, 0.05] for s in rt_slabs), "lost sloped slab"

rt_rps = dump_by_kind(dst_ifc, "RoofPlane")
assert any(abs(rp["props"].get("vault_radius", 0) - 4.5) < 1e-6 for rp in rt_rps), "lost vault_radius"
assert len(dump_by_kind(dst_ifc, "RoofOpening")) == 1
assert len(dump_by_kind(dst_ifc, "Chimney")) == 1
assert len(dump_by_kind(dst_ifc, "GradingPad")) == 1

rt_pbs = dump_by_kind(dst_ifc, "Panelboard")
assert len(rt_pbs) == 1 and rt_pbs[0]["props"]["max_amps"] == 100.0
rt_cirs = dump_by_kind(dst_ifc, "Circuit")
assert len(rt_cirs) == 1 and rt_cirs[0]["props"]["panel"] == {"ref": rt_pbs[0]["globalId"]}, (rt_cirs, rt_pbs)

rt_segs = dump_by_kind(dst_ifc, "Segment")
assert len(rt_segs) == 1
sp = rt_segs[0]["props"]
assert sp["waypoints"] == [3.0, 1.0, 0.42]
assert abs(sp["slope"] - 0.02) < 1e-6
assert abs(sp["invert_start"] - 0.5) < 1e-6
assert abs(sp["invert_end"] - 0.34) < 1e-6
assert sp["fittings"] == ["elbow_90_lr", "tee_branch"]

assert len(dump_by_kind(dst_ifc, "AssemblyDefinition")) == 1
assert len(dump_by_kind(dst_ifc, "AssemblyInstance")) == 1
rt_tasks = dump_by_kind(dst_ifc, "ScheduleTask")
assert len(rt_tasks) == 2 and any("predecessors" in t["props"] for t in rt_tasks)
assert len(dump_by_kind(dst_ifc, "SectionMarker")) == 1
rt_dms = dump_by_kind(dst_ifc, "DetailMarker")
assert len(rt_dms) == 1 and rt_dms[0]["props"]["scale"] == 10.0
rt_mats = {m["props"]["name"]: m["props"] for m in dump_by_kind(dst_ifc, "Material")}
assert rt_mats["FacingBrick"]["embodied_carbon"] == 0.24
assert rt_mats["TripleGlazing"]["shgc"] == 0.42
# Re-validating imported project should have zero dangling refs or schema issues.
val = json.loads(run(["validate", dst_ifc, "--json"]).stdout)
assert not val["dangling"], f"dangling refs after IFC import: {val['dangling']}"
print("[2/4] Lossless parametric IFC4X3_ADD2 + ifcJSON round-trip import OK")

# ------------------------------------------------------------------ 3. gbXML export validation
gbxml_path = os.path.join(tmp, "model.xml")
run(["export", src, "--format", "gbxml", "--view", "plan:L0@1.2", "--out", gbxml_path], expect=2)
run(["export", src, "--format", "gbxml", "--depth", "4", "--out", gbxml_path], expect=2)
run(["export", src, "--format", "gbxml", "--out", gbxml_path])

tree = ET.parse(gbxml_path)
groot = tree.getroot()
ns = {"g": "http://www.gbxml.org/schema"}
assert groot.tag == "{http://www.gbxml.org/schema}gbXML", groot.tag
loc = groot.find(".//g:Location", ns)
assert abs(float(loc.find("g:Latitude", ns).text) - 51.5074) < 1e-4
assert abs(float(loc.find("g:Longitude", ns).text) - (-0.1278)) < 1e-4
assert abs(float(loc.find("g:Elevation", ns).text) - 12.5) < 1e-4

arch_res = json.loads(run(["solve", src, "--trade", "arch", "--json"]).stdout)
spaces = groot.findall(".//g:Space", ns)
assert len(spaces) == len(arch_res["rooms"]), (len(spaces), len(arch_res["rooms"]))
assert abs(float(spaces[0].find("g:Area", ns).text) - arch_res["rooms"][0]["area"]) < 1e-2

all_ids = {el.attrib["id"] for el in groot.iter() if "id" in el.attrib}
for ref_attr in ("constructionIdRef", "layerIdRef", "materialIdRef", "windowTypeIdRef", "zoneIdRef", "spaceIdRef"):
    for el in groot.iter():
        if ref_attr in el.attrib:
            assert el.attrib[ref_attr] in all_ids, f"unresolved {ref_attr}={el.attrib[ref_attr]}"

surfaces = groot.findall(".//g:Surface", ns)
assert any(s.attrib["surfaceType"] == "ExteriorWall" for s in surfaces)
assert any(s.attrib["surfaceType"] == "Roof" for s in surfaces)
assert any(s.attrib["surfaceType"] == "SlabOnGrade" for s in surfaces)

openings = groot.findall(".//g:Opening", ns)
assert len(openings) == 2, len(openings)
win_wt = groot.find(".//g:WindowType", ns)
assert win_wt is not None
assert float(win_wt.find("g:U-value", ns).text) > 0.0
assert abs(float(win_wt.find("g:SolarHeatGainCoeff", ns).text) - 0.42) < 1e-6
print("[3/4] gbXML export well-formedness, areas, U-values, SHGC & ID refs OK")

# ------------------------------------------------------------------ 4. BCF 3.0 viewpoints, XSD validation & PNG snapshot
vp_persp = json.dumps({
    "eye": [10.0, -9.0, 7.0],
    "target": [3.0, 2.0, 1.5],
    "fov": 52.0,
    "section_box": [-1.0, -1.0, -0.5, 7.0, 5.0, 4.0],
    "selection": ["W_E"],
    "visibility": {"default_visibility": False, "exceptions": ["W_S", "W_E"]},
})
vp_ortho = json.dumps({
    "eye": [3.0, -10.0, 2.0],
    "target": [3.0, 2.0, 1.5],
    "ortho": 8.0,
})
g1 = run(["bcf", src, "create", "--title", "Facade crack", "--entity", "W_S", "--viewpoint", vp_persp]).stdout.strip()
g2 = run(["bcf", src, "create", "--title", "Ortho check", "--entity", "W_N", "--viewpoint", vp_ortho]).stdout.strip()
bcf_path = os.path.join(tmp, "issues.bcf")
run(["bcf", src, "export", bcf_path])

xsd_dir = os.path.join(root, ".oracles", "bcf-xsd")
schemas = {
    "version": xmlschema.XMLSchema(os.path.join(xsd_dir, "version.xsd")),
    "extensions": xmlschema.XMLSchema(os.path.join(xsd_dir, "extensions.xsd")),
    "markup": xmlschema.XMLSchema(os.path.join(xsd_dir, "markup.xsd")),
    "visinfo": xmlschema.XMLSchema(os.path.join(xsd_dir, "visinfo.xsd")),
}

with zipfile.ZipFile(bcf_path, "r") as zf:
    names = zf.namelist()
    assert "bcf.version" in names
    schemas["version"].validate(zf.read("bcf.version"))
    if "extensions.xml" in names:
        schemas["extensions"].validate(zf.read("extensions.xml"))
    for name in names:
        if name.endswith("/markup.bcf"):
            schemas["markup"].validate(zf.read(name))
        elif name.endswith(".bcfv"):
            schemas["visinfo"].validate(zf.read(name))

    # Check topic 1 details: camera, 6 clipping planes, selection, visibility, genuine PNG snapshot.
    vis1 = ET.fromstring(next(zf.read(n) for n in names if n.startswith(f"{g1}/") and n.endswith(".bcfv")))
    assert vis1.find("PerspectiveCamera") is not None
    assert abs(float(vis1.find("PerspectiveCamera/FieldOfView").text) - 52.0) < 1e-6
    assert len(vis1.findall("ClippingPlanes/ClippingPlane")) == 6
    assert len(vis1.findall("Components/Selection/Component")) == 2
    vis_el = vis1.find("Components/Visibility")
    assert vis_el is not None and vis_el.attrib["DefaultVisibility"] == "false"
    assert len(vis_el.findall("Exceptions/Component")) == 2

    vis2 = ET.fromstring(next(zf.read(n) for n in names if n.startswith(f"{g2}/") and n.endswith(".bcfv")))
    assert vis2.find("OrthogonalCamera") is not None
    assert abs(float(vis2.find("OrthogonalCamera/ViewToWorldScale").text) - 8.0) < 1e-6

    snap_name = f"{g1}/snapshot.png"
    assert snap_name in names, f"missing {snap_name} in {names}"
    png = zf.read(snap_name)
    assert png.startswith(b"\x89PNG\r\n\x1a\n") and len(png) > 1024, f"invalid/tiny PNG ({len(png)} bytes)"
    w, h = struct.unpack(">II", png[16:24])
    assert w >= 64 and h >= 64, (w, h)
    # Confirm non-uniform pixel content inside IDAT payload.
    idat = b""
    pos = 8
    while pos < len(png):
        clen = struct.unpack(">I", png[pos:pos+4])[0]
        ctype = png[pos+4:pos+8]
        if ctype == b"IDAT":
            idat += png[pos+8:pos+8+clen]
        pos += 12 + clen
    raw_px = zlib.decompress(idat)
    assert len(set(raw_px)) > 8, "snapshot PNG appears blank/uniform"

# Re-import BCF into dst_ifc and verify issues round-trip cleanly.
run(["bcf", dst_ifc, "import", bcf_path])
iss = show(dst_ifc, g1)
assert iss["props"]["title"] == "Facade crack"
assert len(iss["props"]["bcf_viewpoints"]) == 1
assert len(iss["props"]["bcf_viewpoints"][0]) == 5 # includes clipping planes + visibility
print(f"[4/4] BCF 3.0 XSD validation (version/extensions/markup/visinfo), viewpoints & PNG snapshot ({w}x{h}, {len(png)}B) OK")
PY

echo "PASS: T26.1"
