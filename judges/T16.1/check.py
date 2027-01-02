"""External-oracle judge for T16.1:
- Exact per-room host-wall interval projection (3 rooms sharing one exterior wall, straddling
  window, and internal partition window) cross-checked against shapely.
- bim-codes daylight_ratio_min, egress_clear_area_min, egress_sill_max use exact clipped spans.
- Deterministic openings[].tag (explicit tags honored, auto-numbered D01/W01 without collisions).
- Complete multi-element boq[] conservation across wall, slab, roof, roof_covering, roof_eaves,
  foundation, column, beam, chimney, stair, railing, opening, glazing, finish, and mep (incl. electrical).
- v3 Datalog relations opening_tag/2, chimney/1, section_marker/2 verified via bim-mcp.
"""
import json
import math
import os
import subprocess
import sys

from shapely.geometry import LineString, Polygon

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "lib"))
import v2  # noqa: E402


def mcp_query(mcp_bin, project_dir, program, atom):
    reqs = [
        {
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "judge-t16-1", "version": "1.0"},
            },
        },
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "query",
                "arguments": {"program": program, "query": atom},
            },
        },
    ]
    proc = subprocess.run(
        [mcp_bin, project_dir],
        input="\n".join(json.dumps(r) for r in reqs) + "\n",
        capture_output=True,
        text=True,
        timeout=60,
    )
    if proc.returncode != 0:
        v2.fail(f"bim-mcp exited {proc.returncode}: {proc.stderr.strip()[:400]}")
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        if msg.get("id") == 1:
            res = msg.get("result", {})
            if res.get("isError"):
                v2.fail(f"MCP query {atom!r} failed: {res}")
            return res["structuredContent"]["rows"]
    v2.fail(f"MCP returned no response for query {atom!r}")


def clipped_len_shapely(room_edge_line, wall_line, offset, width):
    """Independently clip [offset, offset + width] along wall_line onto room_edge_line using shapely."""
    length = wall_line.length
    p0 = wall_line.interpolate(max(0.0, offset))
    p1 = wall_line.interpolate(min(length, offset + width))
    win_seg = LineString([p0, p1])
    inter = room_edge_line.intersection(win_seg)
    return inter.length if not inter.is_empty else 0.0


def test_shared_wall_and_codes(bim):
    d = bim.project("t16_1_shared")

    # 12 m south wall WS (0,0)->(12,0) shared by 3 rooms:
    # Living: [0, 5] x [0, 4]
    # Bedroom: [5, 9] x [0, 4]
    # Tiny WC: [9, 12] x [0, 4]
    # Exterior thickness = 0.20 (half = 0.10), interior thickness = 0.10 (half = 0.05).
    ops = v2.ops_doc(
        v2.create("M_BRICK", "Material", {"name": "Brick", "conductivity": 0.77, "density": 1800.0}),
        v2.create("M_STUD", "Material", {"name": "Stud", "conductivity": 0.13, "density": 500.0}),
        v2.create("WT_EXT", "WallType", {"layer_thickness": [0.20], "layer_material": [v2.ref("M_BRICK")]}),
        v2.create("WT_INT", "WallType", {"layer_thickness": [0.10], "layer_material": [v2.ref("M_STUD")]}),
        v2.create("L0", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        v2.create("L1", "Level", {"elevation": 3.0, "name": "First Floor"}),
        v2.create("WS", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 0.0, "x2": 12.0, "y2": 0.0, "height": 3.0}),
        v2.create("WN", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 12.0, "y1": 4.0, "x2": 0.0, "y2": 4.0, "height": 3.0}),
        v2.create("WW", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 4.0, "x2": 0.0, "y2": 0.0, "height": 3.0}),
        v2.create("WE", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 12.0, "y1": 0.0, "x2": 12.0, "y2": 4.0, "height": 3.0}),
        v2.create("P1", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_INT"), "x1": 5.0, "y1": 0.0, "x2": 5.0, "y2": 4.0, "height": 3.0}),
        v2.create("P2", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_INT"), "x1": 9.0, "y1": 0.0, "x2": 9.0, "y2": 4.0, "height": 3.0}),
        v2.create("SP_LIV", "Space", {"level": v2.ref("L0"), "x": 2.5, "y": 2.0, "name": "Living", "use": "living"}),
        v2.create("SP_BED", "Space", {"level": v2.ref("L0"), "x": 7.0, "y": 2.0, "name": "Bedroom", "use": "bedroom"}),
        v2.create("SP_WC", "Space", {"level": v2.ref("L0"), "x": 10.5, "y": 2.0, "name": "WC", "use": "bathroom"}),
        # Distinct windows on WS:
        v2.create("W_LIV", "Opening", {"host": v2.ref("WS"), "kind": "window", "offset": 1.0, "width": 2.5, "height": 1.5, "sill": 0.8}),
        # Straddling window: [4.7, 5.3] -> 0.3 m in Living, 0.3 m in Bedroom, 0.0 m in WC
        v2.create("W_STR", "Opening", {"host": v2.ref("WS"), "kind": "window", "offset": 4.7, "width": 0.6, "height": 1.0, "sill": 0.9}),
        # Tiny WC window only: [10.2, 10.8] -> 0.6 * 0.8 = 0.48 m2
        v2.create("W_WC", "Opening", {"host": v2.ref("WS"), "kind": "window", "offset": 10.2, "width": 0.6, "height": 0.8, "sill": 1.2}),
        # Internal partition window on P1: must contribute 0.0 to exterior glazing / egress
        v2.create("W_INT", "Opening", {"host": v2.ref("P1"), "kind": "window", "offset": 1.0, "width": 1.5, "height": 1.2, "sill": 0.9}),
    )
    bim.apply(d, ops, "shared.json")

    res = bim.json(["solve", d, "--trade", "arch"])
    by_space = {r["space_name"]: r for r in res["rooms"]}

    ws_line = LineString([(0.0, 0.0), (12.0, 0.0)])
    windows = [
        (1.0, 2.5, 1.5),
        (4.7, 0.6, 1.0),
        (10.2, 0.6, 0.8),
    ]
    room_specs = [
        ("Living", LineString([(0.0, 0.0), (5.0, 0.0)]), Polygon([(0.1, 0.1), (4.95, 0.1), (4.95, 3.9), (0.1, 3.9)])),
        ("Bedroom", LineString([(5.0, 0.0), (9.0, 0.0)]), Polygon([(5.05, 0.1), (8.95, 0.1), (8.95, 3.9), (5.05, 3.9)])),
        ("WC", LineString([(9.0, 0.0), (12.0, 0.0)]), Polygon([(9.05, 0.1), (11.9, 0.1), (11.9, 3.9), (9.05, 3.9)])),
    ]
    total_glazing_got = 0.0
    total_glazing_exp = sum(w * h for _, w, h in windows)
    for sname, edge_line, inner_poly in room_specs:
        r = by_space[sname]
        exp_glaz = sum(clipped_len_shapely(edge_line, ws_line, off, w) * h for off, w, h in windows)
        exp_ratio = exp_glaz / inner_poly.area
        v2.close(r["area"], inner_poly.area, 1e-6, f"{sname} net area")
        v2.close(r["glazing_ratio"], exp_ratio, 1e-6, f"{sname} exact glazing_ratio")
        total_glazing_got += r["glazing_ratio"] * r["area"]

    v2.close(total_glazing_got, total_glazing_exp, 1e-6, "zero double-counting total glazing area")

    # Bedroom only has 0.3 * 1.0 = 0.30 m2 of straddling exterior window on WS (Living has 3.75 + 0.30 = 4.05 m2).
    # Verify uk-regs catches Bedroom daylight_ratio_min (0.30 / 14.82 = 0.0202 < 0.05) and egress_clear_area_min (0.30 < 0.33)!
    uk = bim.json(["validate", d, "--standard", "uk-regs"], ok=(0, 1))
    uk_viols = [(v["rule"], v["entity"], v["measured"]) for v in uk["violations"]]
    bed_daylight = [v for v in uk_viols if v[1] == "SP_BED" and "daylight" in v[0].lower()]
    bed_egress = [v for v in uk_viols if v[1] == "SP_BED" and "egress" in v[0].lower()]
    if not bed_daylight:
        v2.fail(f"expected uk-regs daylight violation on SP_BED, got {uk_viols}")
    v2.close(bed_daylight[0][2], 0.30 / room_specs[1][2].area, 1e-5, "SP_BED daylight measured")
    if not bed_egress:
        v2.fail(f"expected uk-regs egress violation on SP_BED, got {uk_viols}")
    v2.close(bed_egress[0][2], 0.30, 1e-5, "SP_BED egress_clear_area measured")
    # Living must NOT fail daylight/egress.
    liv_bad = [v for v in uk_viols if v[1] == "SP_LIV"]
    if liv_bad:
        v2.fail(f"unexpected uk-regs violations on SP_LIV: {liv_bad}")

    # Test egress_sill_max: add a tiny high-sill window in Bedroom (sill=1.40, 0.5x0.5=0.25 -> <0.30 straddling so sill comes from straddling 0.9),
    # then widen it to 0.8x0.8=0.64 (>0.30) with sill=1.40 -> uk-regs egress_sill_max must catch sill=1.40 > 1.10!
    bim.apply(d, v2.ops_doc(
        v2.create("W_BED_HIGH", "Opening", {"host": v2.ref("WS"), "kind": "window", "offset": 6.5, "width": 0.8, "height": 0.8, "sill": 1.40}),
    ), "bed_high.json")
    uk2 = bim.json(["validate", d, "--standard", "uk-regs"], ok=(0, 1))
    sill_viols = [v for v in uk2["violations"] if v["entity"] == "SP_BED" and "sill" in v["rule"].lower()]
    if not sill_viols:
        v2.fail(f"expected uk-regs egress_sill_max violation on SP_BED, got {uk2['violations']}")
    v2.close(sill_viols[0]["measured"], 1.40, 1e-6, "SP_BED egress_sill measured")

    # Verify ibc also catches Bedroom egress area if W_BED_HIGH removed? Wait: 0.64 > 0.53 passes ibc area, sill 1.40 > 1.118 fails ibc sill!
    ibc = bim.json(["validate", d, "--standard", "ibc"], ok=(0, 1))
    ibc_sill = [v for v in ibc["violations"] if v["entity"] == "SP_BED" and "sill" in v["rule"].lower()]
    if not ibc_sill:
        v2.fail(f"expected ibc egress_sill_max violation on SP_BED, got {ibc['violations']}")


def test_tags_boq_and_mcp(bim, mcp):
    d = bim.project("t16_1_full")

    # Complete multi-element building covering every BOQ category + tags + Chimney + SectionMarker + electrical conduit.
    ops = v2.ops_doc(
        v2.create("M_BRICK", "Material", {"name": "Brick", "conductivity": 0.77, "density": 1800.0}),
        v2.create("M_INS", "Material", {"name": "MineralWool", "conductivity": 0.035, "density": 40.0}),
        v2.create("M_CONC", "Material", {"name": "Concrete", "conductivity": 1.6, "density": 2400.0, "bearing_capacity": 150000.0}),
        v2.create("M_STEEL", "Material", {"name": "Steel", "conductivity": 50.0, "density": 7850.0}),
        v2.create("M_SLATE", "Material", {"name": "Slate", "conductivity": 0.14, "density": 2600.0}),
        v2.create("M_STONE", "Material", {"name": "Stone", "conductivity": 1.2, "density": 2300.0}),
        v2.create("M_TIMBER", "Material", {"name": "Timber", "conductivity": 0.13, "density": 600.0}),
        v2.create("M_COPPER", "Material", {"name": "Copper", "conductivity": 380.0, "density": 8960.0}),
        v2.create("P_PAINT", "Product", {
            "catalog": "core", "catalog_version": "1", "sku": "PNT1", "category": "finish",
            "name": "White Emulsion", "manufacturer": "TestCo",
        }),
        v2.create("P_TILE", "Product", {
            "catalog": "core", "catalog_version": "1", "sku": "TL1", "category": "roofing",
            "name": "Clay Tile", "manufacturer": "TestCo",
        }),
        v2.create("P_WIN", "Product", {
            "catalog": "core", "catalog_version": "1", "sku": "WN1", "category": "window",
            "name": "Casement Window", "manufacturer": "TestCo", "width": 1.2, "height": 1.2, "sill": 0.9, "kind": "window",
        }),
        v2.create("WT_EXT", "WallType", {
            "layer_thickness": [0.10, 0.10],
            "layer_material": [v2.ref("M_BRICK"), v2.ref("M_INS")],
            "layer_role": ["cladding", "insulation"],
        }),
        v2.create("L0", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        v2.create("L1", "Level", {"elevation": 3.0, "name": "First Floor"}),
        # Walls (6x4 room)
        v2.create("W_S", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 0.0, "x2": 6.0, "y2": 0.0, "height": 3.0, "finish_left": v2.ref("P_PAINT")}),
        v2.create("W_E", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 6.0, "y1": 0.0, "x2": 6.0, "y2": 4.0, "height": 3.0}),
        v2.create("W_N", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 6.0, "y1": 4.0, "x2": 0.0, "y2": 4.0, "height": 3.0}),
        v2.create("W_W", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 4.0, "x2": 0.0, "y2": 0.0, "height": 3.0}),
        # Slab with opening & finish
        v2.create("SL0", "Slab", {
            "level": v2.ref("L0"), "material": v2.ref("M_CONC"), "thickness": 0.2,
            "boundary": [0.0, 0.0, 6.0, 0.0, 6.0, 4.0, 0.0, 4.0],
            "finish_top": v2.ref("P_PAINT"),
        }),
        v2.create("SO0", "SlabOpening", {"host": v2.ref("SL0"), "boundary": [1.0, 1.0, 2.0, 1.0, 2.0, 2.0, 1.0, 2.0]}),
        # Roof + RoofPlane with eaves/gutter
        v2.create("RF0", "Roof", {
            "level": v2.ref("L1"), "covering": v2.ref("P_TILE"), "material": v2.ref("M_SLATE"),
            "fascia_depth": 0.20, "soffit_width": 0.30, "gutter": True,
        }),
        v2.create("RP0", "RoofPlane", {
            "roof": v2.ref("RF0"), "boundary": [-0.3, -0.3, 6.3, -0.3, 6.3, 4.3, -0.3, 4.3],
            "slope": 0.5, "angle": math.pi / 2.0, "thickness": 0.15, "base": 0.0,
        }),
        # Column, Beam, Foundations (strip + pad)
        v2.create("COL1", "Column", {"x": 8.0, "y": 1.0, "base": v2.ref("L0"), "top": v2.ref("L1"), "section_b": 0.3, "section_h": 0.3, "material": v2.ref("M_STEEL")}),
        v2.create("BM1", "Beam", {"level": v2.ref("L1"), "x1": 8.0, "y1": 1.0, "x2": 12.0, "y2": 1.0, "section_b": 0.2, "section_h": 0.4, "material": v2.ref("M_STEEL")}),
        v2.create("F_PAD", "Foundation", {"kind": "pad", "host": v2.ref("COL1"), "width": 1.2, "depth": 0.5, "thickness": 0.4, "material": v2.ref("M_CONC")}),
        v2.create("F_STRIP", "Foundation", {"kind": "strip", "host": v2.ref("W_S"), "width": 0.6, "depth": 0.5, "thickness": 0.3, "material": v2.ref("M_CONC")}),
        # Chimney
        v2.create("CH1", "Chimney", {
            "level": v2.ref("L0"), "height": 5.5, "x": 3.0, "y": 2.0,
            "width": 0.9, "depth": 0.6, "coping_overhang": 0.05, "flue_count": 2,
            "material": v2.ref("M_BRICK"), "coping_material": v2.ref("M_STONE"),
        }),
        # Stair + Railing
        v2.create("ST1", "Stair", {"base": v2.ref("L0"), "top": v2.ref("L1"), "structure": "waist_slab", "waist_thickness": 0.18, "material": v2.ref("M_TIMBER")}),
        v2.create("SF1", "StairFlight", {"stair": v2.ref("ST1"), "x": 10.0, "y": 3.0, "angle": 0.0, "width": 1.0, "riser_count": 15, "tread": 0.25}),
        v2.create("RL1", "Railing", {"level": v2.ref("L0"), "path": [0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 3.0, 4.0, 0.0], "height": 1.0, "material": v2.ref("M_STEEL")}),
        # Openings: mix of explicit and auto tags + glazed door
        v2.create("d_b", "Opening", {"host": v2.ref("W_S"), "kind": "door", "offset": 0.8, "sill": 0.0, "width": 0.9, "height": 2.1, "glazing_ratio": 0.5}),
        v2.create("d_custom", "Opening", {"host": v2.ref("W_S"), "kind": "door", "tag": "D01", "offset": 2.2, "sill": 0.0, "width": 0.9, "height": 2.1}),
        v2.create("d_a", "Opening", {"host": v2.ref("W_S"), "kind": "door", "offset": 3.6, "sill": 0.0, "width": 0.9, "height": 2.1}),
        v2.create("w_b", "Opening", {"host": v2.ref("W_N"), "offset": 1.0, "product": v2.ref("P_WIN")}),
        v2.create("w_a", "Opening", {"host": v2.ref("W_N"), "tag": "W-EX", "offset": 3.0, "product": v2.ref("P_WIN")}),
        # SectionMarker
        v2.create("SEC_A", "SectionMarker", {"label": "A", "x1": 3.0, "y1": -1.0, "x2": 3.0, "y2": 5.0, "direction": "right", "sheet_ref": "A201"}),
        # Hydronic cold_water system with waypoints
        v2.create("SYS_CW", "MepSystem", {"name": "Cold Water", "service": "cold_water", "medium": "water", "density": 1000.0, "viscosity": 0.001}),
        v2.create("P_CW0", "Port", {"system": v2.ref("SYS_CW"), "x": 0.0, "y": 2.0, "z": 1.0, "kind": "source", "pressure": 300000.0}),
        v2.create("P_CW1", "Port", {"system": v2.ref("SYS_CW"), "x": 4.0, "y": 2.0, "z": 1.0, "kind": "sink", "flow": 0.0002}),
        v2.create("SEG_CW", "Segment", {
            "from": v2.ref("P_CW0"), "to": v2.ref("P_CW1"),
            "shape": "round", "diameter": 0.025, "roughness": 1.5e-6,
            "waypoints": [0.0, 2.0, 2.5, 4.0, 2.0, 2.5],
            "material": v2.ref("M_COPPER"),
        }),
        # Electrical system (no density/viscosity) with conduit segment
        v2.create("SYS_EL", "MepSystem", {"name": "Power", "service": "electrical", "medium": "electricity"}),
        v2.create("P_EL0", "Port", {"system": v2.ref("SYS_EL"), "x": 1.0, "y": 0.5, "z": 2.6, "kind": "source"}),
        v2.create("P_EL1", "Port", {"system": v2.ref("SYS_EL"), "x": 5.0, "y": 0.5, "z": 2.6, "kind": "sink"}),
        v2.create("SEG_EL", "Segment", {
            "from": v2.ref("P_EL0"), "to": v2.ref("P_EL1"),
            "shape": "round", "diameter": 0.020, "roughness": 0.0,
        }),
    )
    bim.apply(d, ops, "full.json")

    res = bim.json(["solve", d, "--trade", "arch"])

    # 1. Check deterministic opening tags
    op_tags = {o["id"]: o["tag"] for o in res["openings"]}
    expected_tags = {
        "d_a": "D02",
        "d_b": "D03",
        "d_custom": "D01",
        "w_a": "W-EX",
        "w_b": "W01",
    }
    if op_tags != expected_tags:
        v2.fail(f"opening tags mismatch: got {op_tags}, want {expected_tags}")

    # 2. Check BOQ schema and conservation across ALL categories
    boq = res["boq"]
    allowed_units = {"m3", "m2", "m", "count"}
    by_cat = {}
    for row in boq:
        for k in ("material", "category", "unit", "quantity"):
            if k not in row:
                v2.fail(f"BOQ row missing key {k!r}: {row}")
        if row["unit"] not in allowed_units:
            v2.fail(f"BOQ row has invalid unit: {row}")
        if not isinstance(row["quantity"], (int, float)) or not math.isfinite(row["quantity"]) or row["quantity"] <= 0:
            v2.fail(f"BOQ row has invalid quantity: {row}")
        by_cat.setdefault(row["category"], []).append(row)

    def sum_cat(cat, unit=None):
        return sum(r["quantity"] for r in by_cat.get(cat, []) if unit is None or r["unit"] == unit)

    # Exact wall layer conservation
    wall_vol_sum = sum(w["volume"] for w in res["walls"])
    v2.close(sum_cat("wall", "m3"), wall_vol_sum, 1e-6, "BOQ wall m3 == sum(walls[].volume)")

    # Exact slab conservation
    slab_vol_sum = sum(s["volume"] for s in res["slabs"])
    v2.close(sum_cat("slab", "m3"), slab_vol_sum, 1e-6, "BOQ slab m3 == sum(slabs[].volume)")

    # Roof & roof_covering & roof_eaves
    exp_roof_plan = 6.6 * 4.6
    exp_roof_vol = exp_roof_plan * 0.15
    exp_roof_area = exp_roof_plan * math.sqrt(1.0 + 0.5 ** 2)
    v2.close(sum_cat("roof", "m3"), exp_roof_vol, 1e-3, "BOQ roof m3")
    v2.close(sum_cat("roof_covering", "m2"), exp_roof_area, 1e-3, "BOQ roof_covering m2")
    if sum_cat("roof_eaves", "m") <= 0:
        v2.fail(f"BOQ roof_eaves linear metres missing: {by_cat.get('roof_eaves')}")
    if sum_cat("roof_eaves", "m2") <= 0:
        v2.fail(f"BOQ roof_eaves soffit m2 missing: {by_cat.get('roof_eaves')}")

    # Column, Beam, Foundation
    v2.close(sum_cat("column", "m3"), 0.3 * 0.3 * 3.0, 1e-5, "BOQ column m3")
    v2.close(sum_cat("beam", "m3"), 0.2 * 0.4 * 4.0, 1e-5, "BOQ beam m3")
    pad_vol = 1.2 * 1.2 * 0.4
    strip_vol = 6.0 * 0.6 * 0.3
    # Note: strip foundation under W_S may be mitered at corners, so exact lower bound > 0 and close to strip+pad
    fnd_got = sum_cat("foundation", "m3")
    v2.close(fnd_got, pad_vol + strip_vol, 0.15, "BOQ foundation m3 (pad + mitered strip)")

    # Chimney (shaft + coping + flue pots)
    chim_shaft_vol = 0.9 * 0.6 * 5.5
    chim_coping_vol = 1.0 * 0.7 * 0.10
    chim_got = sum_cat("chimney", "m3")
    if chim_got < chim_shaft_vol + chim_coping_vol:
        v2.fail(f"BOQ chimney m3 {chim_got} < shaft+coping {chim_shaft_vol + chim_coping_vol}")

    # Stair & Railing
    if sum_cat("stair", "m3") <= 0:
        v2.fail(f"BOQ stair m3 missing: {by_cat.get('stair')}")
    v2.close(sum_cat("railing", "m"), 7.0, 1e-6, "BOQ railing m")

    # Opening count & glazing m2 (2 windows @ 1.44 + 1 half-glazed door @ 0.9*2.1*0.5)
    v2.close(sum_cat("opening", "count"), 5.0, 1e-9, "BOQ opening count")
    exp_glass = 2 * (1.2 * 1.2) + (0.9 * 2.1 * 0.5)
    v2.close(sum_cat("glazing", "m2"), exp_glass, 1e-6, "BOQ glazing m2")

    # Finishes m2 (W_S side_area + SL0 area)
    ws_side = next(w["side_area"] for w in res["walls"] if w["id"] == "W_S")
    sl0_area = next(s["area"] for s in res["slabs"] if s["id"] == "SL0")
    v2.close(sum_cat("finish", "m2"), ws_side + sl0_area, 1e-6, "BOQ finish m2")

    # MEP m: cold_water polyline (1.5 + 4.0 + 1.5 = 7.0 m) + electrical conduit (4.0 m) = 11.0 m
    mep_rows = by_cat.get("mep", [])
    cw_rows = [r for r in mep_rows if "cold_water" in r["material"] and "DN25" in r["material"]]
    el_rows = [r for r in mep_rows if "electrical" in r["material"] and "DN20" in r["material"]]
    if not cw_rows:
        v2.fail(f"BOQ missing cold_water DN25 row: {mep_rows}")
    if not el_rows:
        v2.fail(f"BOQ missing electrical DN20 row: {mep_rows}")
    v2.close(sum(r["quantity"] for r in cw_rows), 7.0, 1e-6, "BOQ cold_water routed length")
    v2.close(sum(r["quantity"] for r in el_rows), 4.0, 1e-6, "BOQ electrical conduit length")

    # 3. Verify v3 Datalog relations via bim-mcp
    tag_rows = mcp_query(mcp, d, "", "opening_tag(O, T)")
    got_mcp_tags = {row[0]: row[1] for row in tag_rows}
    if got_mcp_tags != expected_tags:
        v2.fail(f"MCP opening_tag mismatch: got {got_mcp_tags}, want {expected_tags}")

    chim_rows = mcp_query(mcp, d, "", "chimney(C)")
    if chim_rows != [["CH1"]]:
        v2.fail(f"MCP chimney(C) mismatch: got {chim_rows}, want [['CH1']]")

    sec_rows = mcp_query(mcp, d, "", "section_marker(S, L)")
    if sec_rows != [["SEC_A", "A"]]:
        v2.fail(f"MCP section_marker(S, L) mismatch: got {sec_rows}, want [['SEC_A', 'A']]")

    # Stratified join using opening_tag
    door_tag_rows = mcp_query(
        mcp,
        d,
        'door_tag(O, T) :- opening_tag(O, T), prop(O, "kind", "door").',
        "door_tag(O, T)",
    )
    if door_tag_rows != [["d_a", "D02"], ["d_b", "D03"], ["d_custom", "D01"]]:
        v2.fail(f"MCP joined door_tag(O, T) mismatch: got {door_tag_rows}")


def main():
    if len(sys.argv) < 3:
        v2.fail("usage: check.py <bim-bin> <bim-mcp-bin>")
    bim = v2.Bim(sys.argv[1])
    mcp = sys.argv[2]
    test_shared_wall_and_codes(bim)
    test_tags_boq_and_mcp(bim, mcp)


if __name__ == "__main__":
    main()
