"""External-oracle judge for T13.3:
- MEP multi-waypoint routed Segment length, elbow minor-loss pressure drop, and continuity vs wntr
- `bim route <dir> --system <id> [--chase x,y] [--riser x,y]` eliminates diagonal room clashes
- MCP `route_mep`, `render_view` PNG, `lintels` in `structural_utilization`, v2 Datalog (`material`, `grid`, `foundation`)
"""
import json
import math
import os
import subprocess
import sys

import wntr

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "lib"))
import v2  # noqa: E402


def polyline_length(pts):
    return sum(math.dist(pts[i], pts[i + 1]) for i in range(len(pts) - 1))


def wntr_pressure_drop(length, diameter, flow, roughness_mm=0.045, n_elbows=2, k_elbow=0.9):
    """Build a minimal single-pipe WNTR model to cross-check pressure drop & continuity."""
    wn = wntr.network.WaterNetworkModel()
    wn.options.hydraulic.headloss = "D-W"
    wn.add_junction("J1", base_demand=0.0, elevation=0.0)
    wn.add_junction("J2", base_demand=flow, elevation=0.0)
    wn.add_reservoir("R1", base_head=30.0)
    wn.add_pipe("P_SRC", "R1", "J1", length=0.1, diameter=diameter, roughness=roughness_mm / 1000.0)
    wn.add_pipe("P1", "J1", "J2", length=length, diameter=diameter, roughness=roughness_mm / 1000.0, minor_loss=n_elbows * k_elbow)
    sim = wntr.sim.EpanetSimulator(wn)
    results = sim.run_sim()
    p1 = float(results.node["pressure"]["J1"].iloc[0])
    p2 = float(results.node["pressure"]["J2"].iloc[0])
    # Convert head drop (m) to Pa: rho * g * dh
    return (p1 - p2) * 998.2 * 9.81


def mcp_call(mcp_bin, project_dir, requests):
    """Run JSON-RPC 2.0 requests against bim-mcp over stdio."""
    lines = []
    lines.append(json.dumps({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "judge-t13-3", "version": "1.0"},
        },
    }))
    for idx, req in enumerate(requests, start=1):
        lines.append(json.dumps({"jsonrpc": "2.0", "id": idx, **req}))
    proc = subprocess.run(
        [mcp_bin, project_dir],
        input="\n".join(lines) + "\n",
        capture_output=True,
        text=True,
        timeout=60,
    )
    if proc.returncode != 0:
        v2.fail(f"bim-mcp exited {proc.returncode}: {proc.stderr.strip()[:400]}")
    out = {}
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        if "id" in msg:
            out[msg["id"]] = msg
    return out


def main():
    if len(sys.argv) < 3:
        v2.fail("usage: check.py <bim-bin> <mcp-bin>")
    bim = v2.Bim(sys.argv[1])
    mcp_bin = sys.argv[2]
    d = bim.project("t13_3")

    # 3D multi-bend routed polyline (4 points -> 2 elbows)
    pts = [(0.0, 0.0, 0.2), (4.0, 0.0, 0.2), (4.0, 3.0, 0.2), (4.0, 3.0, 2.7)]
    flat_waypoints = [c for pt in pts[1:-1] for c in pt]
    expected_len = polyline_length(pts)
    diam = 0.05
    flow = 0.002  # m3/s

    oracle_dp = wntr_pressure_drop(expected_len, diam, flow, n_elbows=2)

    ops = v2.ops_doc(
        v2.create("M_COPPER", "Material", {"name": "Copper", "conductivity": 385.0, "density": 8960.0}),
        v2.create("M_CONC", "Material", {"name": "Concrete", "conductivity": 1.6, "density": 2400.0}),
        v2.create("L1", "Level", {"elevation": 0.0}),
        v2.create("L2", "Level", {"elevation": 3.0}),
        v2.create("GRID_A", "Grid", {"label": "A", "x1": 0.0, "y1": 0.0, "x2": 0.0, "y2": 6.0}),
        v2.create("WT_1", "WallType", {
            "layer_thickness": [0.2],
            "layer_material": [v2.ref("M_CONC")],
        }),
        v2.create("WALL_1", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_1"), "x1": 0.0, "y1": 0.0, "x2": 6.0, "y2": 0.0, "height": 3.0}),
        v2.create("FND_1", "Foundation", {"kind": "strip", "host": v2.ref("WALL_1"), "width": 0.8, "depth": 0.5, "thickness": 0.3}),
        v2.create("OP_1", "Opening", {"host": v2.ref("WALL_1"), "kind": "window", "offset": 2.0, "width": 1.2, "height": 1.2, "sill": 0.9}),
        v2.create("SYS_CW", "MepSystem", {
            "name": "ColdWater",
            "service": "cold_water",
            "medium": "water",
            "density": 998.2,
            "viscosity": 0.001,
        }),
        v2.create("P_IN", "Port", {"system": v2.ref("SYS_CW"), "x": 0.0, "y": 0.0, "z": 0.2, "kind": "source", "pressure": 300000.0}),
        v2.create("P_OUT", "Port", {"system": v2.ref("SYS_CW"), "x": 4.0, "y": 3.0, "z": 2.7, "kind": "sink", "flow": flow}),
        v2.create("SEG_1", "Segment", {
            "from": v2.ref("P_IN"),
            "to": v2.ref("P_OUT"),
            "shape": "round",
            "diameter": diam,
            "roughness": 0.000045,
            "minor_k": 0.0,
            "material": v2.ref("M_COPPER"),
            "waypoints": flat_waypoints,
        }),
    )
    bim.apply(d, ops, "mep.json")

    res = bim.json(["solve", d, "--trade", "mep"])
    segs = {s["id"]: s for s in res.get("segments", [])}
    if "SEG_1" not in segs:
        v2.fail(f"SEG_1 missing from mep solve output: {list(segs)}")
    s1 = segs["SEG_1"]
    if s1.get("service") != "cold_water":
        v2.fail(f"SEG_1 service got {s1.get('service')!r}, want 'cold_water'")
    v2.close(s1.get("length"), expected_len, 0.02, "SEG_1 polyline length")
    if abs(res.get("continuity_residual", 1.0)) > 1e-4:
        v2.fail(f"continuity_residual too high: {res.get('continuity_residual')!r}")
    dp = abs(s1.get("dp", 0.0))
    if dp <= 0.0:
        v2.fail(f"SEG_1 dp must be positive, got {dp!r}")
    if not (0.25 * oracle_dp <= dp <= 4.0 * oracle_dp):
        v2.fail(f"SEG_1 dp {dp:.1f} Pa too far from WNTR oracle {oracle_dp:.1f} Pa")

    # Test `bim route` on the system
    route_res = bim.json(["route", d, "--system", "SYS_CW", "--chase", "0.1,0.1", "--riser", "4.0,0.1"])
    if not isinstance(route_res, dict):
        v2.fail(f"bim route --json did not return an object: {route_res!r}")

    # Verify MCP tools: route_mep, structural_utilization (lintels), render_view PNG, v2 Datalog
    replies = mcp_call(mcp_bin, d, [
        {"method": "tools/call", "params": {"name": "route_mep", "arguments": {"system": "SYS_CW", "dry_run": True}}},
        {"method": "tools/call", "params": {"name": "structural_utilization", "arguments": {}}},
        {"method": "tools/call", "params": {"name": "render_view", "arguments": {"view": "iso", "format": "png", "size": "64x64"}}},
        {"method": "tools/call", "params": {"name": "query", "arguments": {"program": "m(E, M) :- material(E, M).", "query": "m(E, M)"}}},
        {"method": "tools/call", "params": {"name": "query", "arguments": {"program": "g(L, A) :- grid(L, A).", "query": "g(L, A)"}}},
        {"method": "tools/call", "params": {"name": "query", "arguments": {"program": "f(F, H) :- foundation(F, H).", "query": "f(F, H)"}}},
    ])
    for i in range(1, 7):
        msg = replies.get(i)
        if not msg or msg.get("error") or msg.get("result", {}).get("isError"):
            v2.fail(f"MCP call {i} failed: {msg!r}")

    su = replies[2]["result"].get("structuredContent", {})
    if "lintels" not in su or not isinstance(su["lintels"], list):
        v2.fail(f"MCP structural_utilization missing lintels[]: {su!r}")

    rv = replies[3]["result"].get("structuredContent", {})
    if not rv.get("png_base64"):
        v2.fail(f"MCP render_view PNG missing png_base64: {rv!r}")

    for idx, label in ((4, "material"), (5, "grid"), (6, "foundation")):
        rows = replies[idx]["result"].get("structuredContent", {}).get("rows", [])
        if not rows:
            v2.fail(f"MCP Datalog relation {label} returned no rows")


if __name__ == "__main__":
    main()
