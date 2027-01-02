"""T15.0 judge: schema v3 atomic clean break, 45 core kinds, v3 props, MCP & Oakridge v3 check."""
import json
import os
import subprocess
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import Bim, create, fail, ops_doc, ref  # noqa: E402

CORE_KINDS = sorted("""Site GradingPad Level Material WallType Wall Opening Slab SlabOpening CurtainWall Stair StairFlight StairLanding
Railing Ramp Roof RoofOpening RoofPlane Chimney Furniture Product Space Foundation Grid Point Column Beam Support
PointLoad LineLoad AreaLoad LoadCombination MepSystem Port Segment Circuit Panelboard Constraint Dimension SectionMarker
DetailMarker Phase DesignOption ScheduleTask ModelLink AssemblyDefinition AssemblyInstance Issue Shape
ComponentDefinition ComponentInstance Guide Scene ConflictDiagnostic GeometryDiagnostic""".split())


def mcp_call(mcp_bin, project_dir, requests):
    payload = "\n".join(json.dumps(r) for r in requests) + "\n"
    r = subprocess.run([mcp_bin, project_dir], input=payload, capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        fail(f"bim-mcp exited {r.returncode}: {r.stderr[-400:]}")
    return [json.loads(line) for line in r.stdout.splitlines() if line.strip()]


def main():
    bim_bin, mcp_bin = sys.argv[1], sys.argv[2]
    b = Bim(bim_bin)

    # 1. Reject schema 1, 2, 3, 5 with exit 2 and no mutation
    d = b.project("reject")
    h0 = b.run(["hash", d]).stdout
    for bad in (1, 2, 3, 5):
        b.apply(d, ops_doc(create("L1", "Level", {"elevation": 0.0}), schema=bad), ok=(2,), name=f"s{bad}.json")
        if b.run(["hash", d]).stdout != h0:
            fail(f"rejected schema {bad} modified project hash")

    # 2. Core kinds == 45
    pl = b.json(["plugin", "list", d])
    got = sorted(pl.get("core_kinds", []))
    if got != CORE_KINDS:
        fail(f"core_kinds mismatch: missing={sorted(set(CORE_KINDS)-set(got))} extra={sorted(set(got)-set(CORE_KINDS))}")

    # 3. Accept schema 3 with new kinds & v3 props
    ops = [
        create("SITE", "Site", {"name": "plot", "earth_depth": 1.5, "display_units": "mm"}),
        create("L1", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        create("L2", "Level", {"elevation": 3.0, "name": "First Floor"}),
        create("M_brick", "Material", {
            "name": "facing brick",
            "base_color": "#a0522d",
            "join_priority": 750,
            "fc": 10e6,
            "bearing_capacity": 150000,
            "texture": "brick",
            "texture_scale": 0.85,
            "hatch_pattern": "brick",
        }),
        create("M_ins", "Material", {"name": "mineral wool", "join_priority": 700, "conductivity": 0.035}),
        create("M_block", "Material", {"name": "blockwork", "join_priority": 500, "fc": 7e6}),
        create("WT", "WallType", {
            "layer_thickness": [0.102, 0.10, 0.10],
            "layer_material": [ref("M_brick"), ref("M_ins"), ref("M_block")],
            "layer_role": ["cladding", "insulation", "core"],
        }),
        create("W1", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("D1", "Opening", {
            "host": ref("W1"), "kind": "door", "tag": "D01", "offset": 1.0, "sill": 0.0, "width": 0.9, "height": 2.1,
            "panel_style": "french", "glazing_ratio": 0.6, "casement_sash": True, "lintel": True, "lintel_height": 0.215,
        }),
        create("R1", "Roof", {
            "level": ref("L2"), "bargeboard_depth": 0.2, "ridge_cap": True, "downpipe": True,
            "framing": "trusses", "rafter_spacing": 0.6, "rafter_depth": 0.15,
        }),
        create("RO1", "RoofOpening", {"host": ref("R1"), "boundary": [1, 1, 2, 1, 2, 2, 1, 2]}),
        create("CH1", "Chimney", {
            "level": ref("L1"), "top": ref("L2"), "x": 1.5, "y": 1.5, "width": 0.8, "depth": 0.6,
            "coping_overhang": 0.05, "flue_count": 2, "flashing": True, "material": ref("M_brick"),
        }),
        create("ST1", "Stair", {"base": ref("L1"), "top": ref("L2")}),
        create("SL1", "StairLanding", {
            "stair": ref("ST1"), "boundary": [0, 0, 1, 0, 1, 1, 0, 1], "elevation": 1.5, "thickness": 0.18,
            "support": "wall_enclosure",
        }),
        create("GA", "Grid", {"label": "A", "x1": 0, "y1": -2, "x2": 0, "y2": 8, "bubbles": "both"}),
        create("SM1", "SectionMarker", {"label": "A", "x1": -1, "y1": 2, "x2": 7, "y2": 2, "direction": "left", "sheet_ref": "A201"}),
    ]
    d3 = b.project("v3")
    b.apply(d3, ops_doc(*ops, schema=4), name="v4.json")
    for eid in ("L1", "RO1", "CH1", "SM1"):
        ent = b.show(d3, eid)
        if ent["props"].get("_schema") != 4:
            fail(f"{eid}: _schema is {ent['props'].get('_schema')!r}, want 4")
    if b.show(d3, "L1")["props"].get("name") != "Ground Floor":
        fail("Level.name did not round-trip")

    # Separate doc for electrical MepSystem schema acceptance (engine support lands in T16.2)
    d_elec = b.project("v4_elec")
    b.apply(d_elec, ops_doc(create("ELEC", "MepSystem", {"name": "power", "service": "electrical", "medium": "electricity"}), schema=4), name="elec.json")
    if b.show(d_elec, "ELEC")["props"].get("service") != "electrical":
        fail("MepSystem electrical service did not round-trip")

    # 4. MCP check
    resps = mcp_call(mcp_bin, d3, [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t150", "version": "0"}}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "get_entity", "arguments": {"id": "CH1"}}},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "propose_transaction", "arguments": {"ops": [create("SM2", "SectionMarker", {"label": "B", "x1": 0, "y1": 0, "x2": 4, "y2": 0})]}}},
    ])
    get_resp = next((r for r in resps if r.get("id") == 2), None)
    if not get_resp or get_resp.get("result", {}).get("isError"):
        fail(f"MCP get_entity CH1 failed: {get_resp}")
    sc = get_resp["result"].get("structuredContent", {})
    if sc.get("props", {}).get("_schema") != 4:
        fail(f"MCP get_entity CH1 _schema={sc.get('props', {}).get('_schema')!r}, want 4")
    prop_resp = next((r for r in resps if r.get("id") == 3), None)
    if not prop_resp or prop_resp.get("result", {}).get("isError"):
        fail(f"MCP propose_transaction SectionMarker failed: {prop_resp}")

    # 5. Oakridge House example migrated to schema 4
    oak_ent = b.show("examples/oakridge-house", "L0_GROUND")
    if oak_ent["props"].get("_schema") != 4:
        fail(f"examples/oakridge-house L0_GROUND _schema={oak_ent['props'].get('_schema')!r}, want 4")

    print("T15.0 python checks passed")


if __name__ == "__main__":
    main()
