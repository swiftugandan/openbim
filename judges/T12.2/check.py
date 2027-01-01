"""External-oracle checker for T12.2: IFC4 MEP export + ifcJSON + symmetric round-trip import.

Usage:
  check.py fixture <tmp_dir>
  check.py check <tmp_dir>
"""
import json
import math
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import v2


def build_fixture(tmp_dir):
    ops = [
        v2.create("site", "Site", {
            "name": "T12.2 House Site",
            "ground_elevation": 0.0,
            "true_north_angle": 0.2,
            "display_units": "mm",
        }),
        v2.create("lvl0", "Level", {"elevation": 0.0}),
        v2.create("lvl1", "Level", {"elevation": 3.0}),
        v2.create("grid-a", "Grid", {"label": "A", "x1": 0.0, "y1": -1.0, "x2": 0.0, "y2": 7.0}),
        v2.create("mat-brick", "Material", {"name": "Brick", "density": 1800.0, "conductivity": 0.77, "base_color": "#b45a3c"}),
        v2.create("mat-conc", "Material", {"name": "Concrete", "density": 2400.0, "conductivity": 1.4, "E": 30e9, "base_color": "#b0b4b8"}),
        v2.create("mat-steel", "Material", {"name": "Steel", "density": 7850.0, "conductivity": 50.0, "E": 210e9, "fy": 355e6, "base_color": "#7b848c"}),
        v2.create("mat-copper", "Material", {"name": "Copper", "density": 8960.0, "conductivity": 400.0, "base_color": "#b87333"}),
        v2.create("wt-ext", "WallType", {"layer_thickness": [0.2], "layer_material": [v2.ref("mat-brick")]}),
        v2.create("w-s", "Wall", {"level": v2.ref("lvl0"), "x1": 0.0, "y1": 0.0, "x2": 8.0, "y2": 0.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        v2.create("w-e", "Wall", {"level": v2.ref("lvl0"), "x1": 8.0, "y1": 0.0, "x2": 8.0, "y2": 6.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        v2.create("w-n", "Wall", {"level": v2.ref("lvl0"), "x1": 8.0, "y1": 6.0, "x2": 0.0, "y2": 6.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        v2.create("w-w", "Wall", {"level": v2.ref("lvl0"), "x1": 0.0, "y1": 6.0, "x2": 0.0, "y2": 0.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        v2.create("door-1", "Opening", {"host": v2.ref("w-s"), "kind": "door", "offset": 1.0, "sill": 0.0, "width": 0.9, "height": 2.1, "swing": "left_in"}),
        v2.create("win-1", "Opening", {"host": v2.ref("w-s"), "kind": "window", "offset": 4.0, "sill": 0.9, "width": 1.5, "height": 1.2}),
        v2.create("slab-0", "Slab", {"level": v2.ref("lvl0"), "boundary": [0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0], "thickness": 0.2, "material": v2.ref("mat-conc")}),
        v2.create("slab-open", "SlabOpening", {"host": v2.ref("slab-0"), "boundary": [1.0, 1.0, 2.5, 1.0, 2.5, 2.0, 1.0, 2.0]}),
        v2.create("roof-1", "Roof", {"level": v2.ref("lvl1"), "material": v2.ref("mat-brick")}),
        v2.create("rp-1", "RoofPlane", {"roof": v2.ref("roof-1"), "boundary": [0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0], "slope": 0.25, "angle": math.pi / 2.0, "thickness": 0.2, "base": 0.0}),
        v2.create("stair-1", "Stair", {"base": v2.ref("lvl0"), "top": v2.ref("lvl1"), "structure": "waist_slab", "waist_thickness": 0.18, "material": v2.ref("mat-conc")}),
        v2.create("flight-1", "StairFlight", {"stair": v2.ref("stair-1"), "x": 1.5, "y": 1.5, "z": 0.0, "angle": 0.0, "width": 1.0, "riser_count": 8, "tread": 0.28}),
        v2.create("landing-1", "StairLanding", {"stair": v2.ref("stair-1"), "boundary": [3.74, 1.0, 4.74, 1.0, 4.74, 2.0, 3.74, 2.0], "elevation": 1.5, "thickness": 0.18}),
        v2.create("rail-1", "Railing", {"level": v2.ref("lvl0"), "stair": v2.ref("stair-1"), "side": "right", "height": 1.0, "material": v2.ref("mat-steel")}),
        v2.create("col-1", "Column", {"x": 4.0, "y": 3.0, "base": v2.ref("lvl0"), "top": v2.ref("lvl1"), "section_b": 0.25, "section_h": 0.25, "material": v2.ref("mat-conc")}),
        v2.create("beam-1", "Beam", {"level": v2.ref("lvl1"), "x1": 0.0, "y1": 3.0, "x2": 8.0, "y2": 3.0, "section_b": 0.2, "section_h": 0.35, "material": v2.ref("mat-steel")}),
        v2.create("fdn-pad", "Foundation", {"kind": "pad", "host": v2.ref("col-1"), "width": 1.0, "depth": 0.5, "thickness": 0.3, "material": v2.ref("mat-conc")}),
        v2.create("space-1", "Space", {"level": v2.ref("lvl0"), "x": 4.0, "y": 3.0, "name": "Main Hall", "use": "living"}),
        # MEP: water system with routed waypoints
        v2.create("sys-cw", "MepSystem", {
            "name": "Cold Water",
            "service": "cold_water",
            "medium": "water",
            "density": 998.0,
            "viscosity": 0.001002,
        }),
        v2.create("p-src", "Port", {"system": v2.ref("sys-cw"), "x": 0.5, "y": 0.5, "z": 0.5, "kind": "source", "pressure": 300000.0}),
        v2.create("p-snk", "Port", {"system": v2.ref("sys-cw"), "x": 6.5, "y": 4.5, "z": 0.5, "kind": "sink", "flow": 0.0004}),
        v2.create("seg-cw1", "Segment", {
            "from": v2.ref("p-src"),
            "to": v2.ref("p-snk"),
            "shape": "round",
            "diameter": 0.025,
            "waypoints": [0.5, 4.5, 0.5, 6.5, 4.5, 0.5],
            "roughness": 0.000015,
            "minor_k": 0.5,
            "service": "cold_water",
            "material": v2.ref("mat-copper"),
        }),
        # MEP: HVAC supply air duct
        v2.create("sys-air", "MepSystem", {
            "name": "Supply Air",
            "service": "supply_air",
            "medium": "air",
            "density": 1.2,
            "viscosity": 0.0000181,
        }),
        v2.create("p-air-src", "Port", {"system": v2.ref("sys-air"), "x": 0.5, "y": 2.0, "z": 2.6, "kind": "source", "pressure": 250.0}),
        v2.create("p-air-snk", "Port", {"system": v2.ref("sys-air"), "x": 7.0, "y": 2.0, "z": 2.6, "kind": "sink", "flow": 0.15}),
        v2.create("seg-air1", "Segment", {
            "from": v2.ref("p-air-src"),
            "to": v2.ref("p-air-snk"),
            "shape": "rect",
            "width": 0.3,
            "height": 0.2,
            "roughness": 0.00015,
            "service": "supply_air",
        }),
        # Electrical circuit
        v2.create("sys-elec", "MepSystem", {
            "name": "Lighting",
            "service": "heating",
            "medium": "air",
            "density": 1.2,
            "viscosity": 0.0000181,
        }),
        v2.create("p-panel", "Port", {"system": v2.ref("sys-elec"), "x": 0.2, "y": 0.2, "z": 1.5, "kind": "source", "pressure": 0.0}),
        v2.create("p-load1", "Port", {"system": v2.ref("sys-elec"), "x": 4.0, "y": 3.0, "z": 2.8, "kind": "sink", "flow": 0.0}),
        v2.create("cir-1", "Circuit", {
            "panel": v2.ref("p-panel"),
            "voltage": 230.0,
            "loads": [v2.ref("p-load1")],
            "load_watts": [1500.0],
            "conductor_area": 0.0000025,
            "resistivity": 1.72e-8,
            "length": 12.0,
        }),
    ]
    with open(os.path.join(tmp_dir, "ops.json"), "w") as f:
        json.dump(v2.ops_doc(*ops), f, indent=2)


def _kind_counts(list_json):
    items = list_json if isinstance(list_json, list) else list_json.get("entities", [])
    counts = {}
    for e in items:
        k = e.get("kind")
        if k:
            counts[k] = counts.get(k, 0) + 1
    return counts


def _check_round_trip(label, list_path, src_arch, rt_arch, src_mep, rt_mep):
    with open(list_path) as f:
        counts = _kind_counts(json.load(f))
    required_kinds = [
        "Site", "Grid", "Material", "Wall", "Opening", "Slab", "SlabOpening",
        "Roof", "RoofPlane", "Stair", "StairFlight", "StairLanding", "Railing",
        "Column", "Beam", "Foundation", "Space", "MepSystem", "Port", "Segment",
    ]
    missing = [k for k in required_kinds if counts.get(k, 0) < 1]
    if missing:
        v2.fail(f"{label} round-trip degraded or dropped parametric kinds: {missing} (have {sorted(counts.items())})")

    # Room area parity within 1e-4
    src_rooms = sorted(r.get("area", 0.0) for r in src_arch.get("rooms", []))
    rt_rooms = sorted(r.get("area", 0.0) for r in rt_arch.get("rooms", []))
    if len(src_rooms) != len(rt_rooms):
        v2.fail(f"{label} room count mismatch: src={len(src_rooms)} rt={len(rt_rooms)}")
    for a, b in zip(src_rooms, rt_rooms):
        if abs(a - b) > 1e-4:
            v2.fail(f"{label} room area mismatch: src={a} rt={b} (diff {abs(a-b)})")

    # MEP flow parity within 1e-4
    src_flows = sorted(abs(s.get("flow", 0.0)) for s in src_mep.get("segments", []))
    rt_flows = sorted(abs(s.get("flow", 0.0)) for s in rt_mep.get("segments", []))
    if len(src_flows) != len(rt_flows):
        v2.fail(f"{label} MEP segment count mismatch: src={len(src_flows)} rt={len(rt_flows)}")
    for a, b in zip(src_flows, rt_flows):
        if abs(a - b) > 1e-4:
            v2.fail(f"{label} MEP flow mismatch: src={a} rt={b} (diff {abs(a-b)})")


def check_all(tmp_dir):
    import ifcopenshell
    import ifcopenshell.validate

    ifc_path = os.path.join(tmp_dir, "model.ifc")
    model = ifcopenshell.open(ifc_path)
    if model.schema != "IFC4":
        v2.fail(f"expected IFC4, got {model.schema!r}")
    logger = ifcopenshell.validate.json_logger()
    ifcopenshell.validate.validate(model, logger)
    errors = [s for s in logger.statements if s.get("level") == "error"]
    if errors:
        v2.fail(f"IFC4 schema validation errors: {errors[:3]}")

    # MEP IFC4 classes and port connectivity
    for cls in (
        "IfcDistributionSystem",
        "IfcPipeSegment",
        "IfcDuctSegment",
        "IfcDistributionPort",
        "IfcRelConnectsPorts",
        "IfcDistributionCircuit",
    ):
        if not model.by_type(cls):
            v2.fail(f"missing MEP IFC4 class: {cls}")

    with open(os.path.join(tmp_dir, "src.arch.json")) as f:
        src_arch = json.load(f)
    with open(os.path.join(tmp_dir, "src.mep.json")) as f:
        src_mep = json.load(f)

    for tag in ("rt_ifc", "rt_json"):
        with open(os.path.join(tmp_dir, f"{tag}.arch.json")) as f:
            rt_arch = json.load(f)
        with open(os.path.join(tmp_dir, f"{tag}.mep.json")) as f:
            rt_mep = json.load(f)
        _check_round_trip(tag, os.path.join(tmp_dir, f"{tag}.list.json"), src_arch, rt_arch, src_mep, rt_mep)

    print("T12.2 IFC4 MEP & symmetric round-trip check OK")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "fixture":
        build_fixture(sys.argv[2])
    elif len(sys.argv) == 3 and sys.argv[1] == "check":
        check_all(sys.argv[2])
    else:
        v2.fail("usage: check.py fixture <tmp> | check <tmp>")
