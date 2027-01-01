"""External-oracle judge for T13.1:
- SlabOpening polygon subtraction from rooms[].area and rooms[].volume on the room's own level
- rooms[].space_name from linked Space.name
- rooms[].glazing_ratio = exterior window glazing area / net room floor area
- walls[].u_value from referenced Material.conductivity: U = 1 / (0.13 + sum(t_i / lambda_i) + 0.04)
- openings[] schedule (width, height, area, kind, host)
- boq[] per-material quantity take-offs
"""
import os
import sys

from shapely.geometry import Polygon

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "lib"))
import v2  # noqa: E402


def main():
    if len(sys.argv) < 2:
        v2.fail("usage: check.py <bim-bin>")
    bim = v2.Bim(sys.argv[1])
    d = bim.project("t13_1")

    # Materials with known conductivity (W/mK) and density (kg/m3)
    lam_brick, lam_ins, lam_block = 0.77, 0.035, 0.51
    t_brick, t_ins, t_block = 0.10, 0.10, 0.10

    # Upper-level landing room: inner face 5.7 x 4.7 = 26.79 m2 (6.0 x 5.0 centrelines minus 0.15m half-wall thickness), stairwell void 2.5 x 2.1 = 5.25 m2
    outer_poly = Polygon([(0.15, 0.15), (5.85, 0.15), (5.85, 4.85), (0.15, 4.85)])
    void_poly = Polygon([(1.0, 1.0), (3.5, 1.0), (3.5, 3.1), (1.0, 3.1)])
    expected_net_area = outer_poly.difference(void_poly).area
    story_h = 3.0
    expected_net_vol = expected_net_area * story_h

    win_w, win_h, win_u = 1.5, 1.2, 1.1
    expected_win_area = win_w * win_h
    expected_glazing_ratio = expected_win_area / expected_net_area
    expected_wall_u = 1.0 / (0.13 + (t_brick / lam_brick) + (t_ins / lam_ins) + (t_block / lam_block) + 0.04)

    ops = v2.ops_doc(
        v2.create("M_BRICK", "Material", {"name": "Brick", "conductivity": lam_brick, "density": 1800.0}),
        v2.create("M_INS", "Material", {"name": "MineralWool", "conductivity": lam_ins, "density": 40.0}),
        v2.create("M_BLOCK", "Material", {"name": "ConcreteBlock", "conductivity": lam_block, "density": 1400.0}),
        v2.create("M_CONC", "Material", {"name": "Concrete", "conductivity": 1.6, "density": 2400.0}),
        v2.create("WT_EXT", "WallType", {
            "layer_thickness": [t_brick, t_ins, t_block],
            "layer_material": [v2.ref("M_BRICK"), v2.ref("M_INS"), v2.ref("M_BLOCK")],
        }),
        v2.create("L1", "Level", {"elevation": 0.0}),
        v2.create("L2", "Level", {"elevation": story_h}),
        v2.create("L3", "Level", {"elevation": 2 * story_h}),
        # L2 perimeter walls (x1, y1, x2, y2 per spec/schema.md)
        v2.create("W_S", "Wall", {"level": v2.ref("L2"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 0.0, "x2": 6.0, "y2": 0.0, "height": story_h}),
        v2.create("W_E", "Wall", {"level": v2.ref("L2"), "type": v2.ref("WT_EXT"), "x1": 6.0, "y1": 0.0, "x2": 6.0, "y2": 5.0, "height": story_h}),
        v2.create("W_N", "Wall", {"level": v2.ref("L2"), "type": v2.ref("WT_EXT"), "x1": 6.0, "y1": 5.0, "x2": 0.0, "y2": 5.0, "height": story_h}),
        v2.create("W_W", "Wall", {"level": v2.ref("L2"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 5.0, "x2": 0.0, "y2": 0.0, "height": story_h}),
        # L2 slab + stairwell SlabOpening (flat List[Num] boundaries, SlabOpening.host)
        v2.create("S2", "Slab", {
            "level": v2.ref("L2"),
            "material": v2.ref("M_CONC"),
            "thickness": 0.2,
            "boundary": [0.0, 0.0, 6.0, 0.0, 6.0, 5.0, 0.0, 5.0],
        }),
        v2.create("SO_STAIR", "SlabOpening", {
            "host": v2.ref("S2"),
            "boundary": [1.0, 1.0, 3.5, 1.0, 3.5, 3.1, 1.0, 3.1],
        }),
        # Space metadata for the landing
        v2.create("SP_LANDING", "Space", {"level": v2.ref("L2"), "x": 5.0, "y": 4.0, "name": "Upper Landing", "use": "hall"}),
        # Window and door on L2
        v2.create("WIN_1", "Opening", {"host": v2.ref("W_S"), "kind": "window", "offset": 2.0, "width": win_w, "height": win_h, "sill": 0.9, "u_value": win_u}),
        v2.create("DOOR_1", "Opening", {"host": v2.ref("W_E"), "kind": "door", "offset": 2.0, "width": 0.9, "height": 2.1, "sill": 0.0}),
    )
    bim.apply(d, ops, "arch.json")

    res = bim.json(["solve", d, "--trade", "arch"])
    for key in ("rooms", "walls", "slabs", "openings", "boq"):
        if key not in res or not isinstance(res[key], list):
            v2.fail(f"arch solve output missing list {key!r}")

    l2_rooms = [r for r in res["rooms"] if r.get("level") == "L2"]
    if not l2_rooms:
        v2.fail(f"expected at least one room on L2, got rooms={res['rooms']}")
    landing = next((r for r in l2_rooms if r.get("space_name") == "Upper Landing"), l2_rooms[0])

    if landing.get("space_name") != "Upper Landing":
        v2.fail(f"expected space_name='Upper Landing', got {landing.get('space_name')!r}")

    v2.close(landing.get("area"), expected_net_area, 0.05, "landing net area (outer - SlabOpening)")
    v2.close(landing.get("volume"), expected_net_vol, 0.05, "landing net volume")
    v2.close(landing.get("glazing_ratio"), expected_glazing_ratio, 0.05, "landing glazing_ratio")

    # Wall u_value check
    walls_by_id = {w["id"]: w for w in res["walls"]}
    if "W_S" not in walls_by_id:
        v2.fail(f"W_S missing from walls: {list(walls_by_id)}")
    v2.close(walls_by_id["W_S"].get("u_value"), expected_wall_u, 0.02, "W_S u_value from Material.conductivity")

    # Openings schedule check
    op_by_id = {o["id"]: o for o in res["openings"]}
    for oid, w, h, kind in (("WIN_1", win_w, win_h, "window"), ("DOOR_1", 0.9, 2.1, "door")):
        if oid not in op_by_id:
            v2.fail(f"opening {oid} missing from schedule: {list(op_by_id)}")
        o = op_by_id[oid]
        if o.get("kind") != kind:
            v2.fail(f"{oid}: kind got {o.get('kind')!r}, want {kind!r}")
        v2.close(o.get("area"), w * h, 0.02, f"{oid} area")

    # BOQ check: non-empty with Brick, MineralWool, ConcreteBlock, Concrete
    boq_mats = {item.get("material"): item for item in res["boq"]}
    for mat in ("M_BRICK", "M_INS", "M_BLOCK", "M_CONC"):
        if mat not in boq_mats:
            v2.fail(f"material {mat} missing from boq: {list(boq_mats)}")
        q = boq_mats[mat].get("quantity")
        if not isinstance(q, (int, float)) or q <= 0:
            v2.fail(f"boq quantity for {mat} must be positive, got {q!r}")


if __name__ == "__main__":
    main()
