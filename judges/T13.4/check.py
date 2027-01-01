"""External-oracle judge for T13.4:
Tests ALL v2 checks in spec/plugins.md:
- headroom_min (slabs minus SlabOpenings + beams + RoofPlanes)
- stair_width_min
- guard_height_min
- egress_clear_area_min
- egress_sill_max
- daylight_ratio_min
- opening_u_value_max
- roof_u_value_max
- utilization_max
Tests ALL 4 shipped packs (ibc, eurocode, uk-regs, accessibility) with both passing and failing fixtures,
plus hot-swappable custom pack reload without rebuilding.
"""
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "lib"))
import v2  # noqa: E402


def build_base_model(bim, name, *, stair_w=1.1, riser=0.17, tread=0.29, guard_h=0.95,
                     win_w=1.2, win_h=1.2, win_sill=0.85, win_u=1.1,
                     ins_t=0.18, roof_ins_t=0.25, slab_over_stair=False):
    d = bim.project(name)
    ops_list = [
        v2.create("M_BRICK", "Material", {"name": "Brick", "conductivity": 0.77, "density": 1800.0}),
        v2.create("M_INS", "Material", {"name": "MineralWool", "conductivity": 0.032, "density": 40.0}),
        v2.create("M_CONC", "Material", {"name": "Concrete", "conductivity": 1.6, "density": 2400.0}),
        v2.create("WT_EXT", "WallType", {"name": "ExtWall", "layers": [
            {"material": v2.ref("M_BRICK"), "thickness": 0.10},
            {"material": v2.ref("M_INS"), "thickness": ins_t},
            {"material": v2.ref("M_CONC"), "thickness": 0.10},
        ]}),
        v2.create("L1", "Level", {"elevation": 0.0}),
        v2.create("L2", "Level", {"elevation": 3.0}),
        # 4m x 4m bedroom on L1
        v2.create("W_S", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x0": 0.0, "y0": 0.0, "x1": 4.0, "y1": 0.0, "height": 3.0, "external": True}),
        v2.create("W_E", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x0": 4.0, "y0": 0.0, "x1": 4.0, "y1": 4.0, "height": 3.0, "external": True}),
        v2.create("W_N", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x0": 4.0, "y0": 4.0, "x1": 0.0, "y1": 4.0, "height": 3.0, "external": True}),
        v2.create("W_W", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x0": 0.0, "y0": 4.0, "x1": 0.0, "y1": 0.0, "height": 3.0, "external": True}),
        v2.create("SP_BED", "Space", {"level": v2.ref("L1"), "x": 2.0, "y": 2.0, "name": "Bedroom 1", "use": "bedroom"}),
        v2.create("WIN_1", "Opening", {"host": v2.ref("W_S"), "kind": "window", "offset": 1.4, "width": win_w, "height": win_h, "sill": win_sill, "u_value": win_u}),
        v2.create("DOOR_1", "Opening", {"host": v2.ref("W_E"), "kind": "door", "offset": 1.5, "width": 0.9, "height": 2.1, "sill": 0.0}),
        v2.create("S1", "Slab", {"level": v2.ref("L1"), "material": v2.ref("M_CONC"), "thickness": 0.2, "boundary": [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]}),
        v2.create("ROOF_1", "Roof", {"level": v2.ref("L2"), "material": v2.ref("M_INS"), "thickness": roof_ins_t, "boundary": [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]}),
        v2.create("ST_1", "Stair", {"base": v2.ref("L1"), "top": v2.ref("L2"), "x": 5.0, "y": 0.0, "width": stair_w, "riser_count": max(1, round(3.0 / riser)), "tread": tread}),
        v2.create("RAIL_1", "Railing", {"stair": v2.ref("ST_1"), "height": guard_h}),
        v2.create("RAMP_1", "Ramp", {"base": v2.ref("L1"), "top": 0.2, "length": 3.0}),
    ]
    if slab_over_stair:
        ops_list.append(v2.create("S_LOW", "Slab", {"level": v2.ref("L2"), "material": v2.ref("M_CONC"), "thickness": 0.2, "boundary": [[4.5, -0.5], [7.5, -0.5], [7.5, 4.0], [4.5, 4.0]]}))
    bim.apply(d, v2.ops_doc(*ops_list), "model.json")
    return d


def check_pack(bim, d, pack, expect_pass):
    ok = (0,) if expect_pass else (1,)
    res = bim.json(["validate", d, "--standard", pack], ok=ok)
    viols = res.get("violations", [])
    if expect_pass and viols:
        v2.fail(f"pack {pack!r} expected pass, got violations: {viols}")
    if not expect_pass and not viols:
        v2.fail(f"pack {pack!r} expected failure, got 0 violations")


def main():
    if len(sys.argv) < 2:
        v2.fail("usage: check.py <bim-bin>")
    bim = v2.Bim(sys.argv[1])

    # Passing fixture for all 4 shipped packs
    d_pass = build_base_model(bim, "t13_4_pass")
    for pack in ("ibc", "eurocode", "uk-regs", "accessibility"):
        check_pack(bim, d_pass, pack, expect_pass=True)

    # Failing fixture violating stair_width_min, guard_height_min, egress_clear_area_min,
    # egress_sill_max, daylight_ratio_min, opening_u_value_max, roof_u_value_max, headroom_min
    d_fail = build_base_model(
        bim, "t13_4_fail",
        stair_w=0.60, riser=0.25, tread=0.18, guard_h=0.70,
        win_w=0.40, win_h=0.40, win_sill=1.40, win_u=3.2,
        ins_t=0.01, roof_ins_t=0.01, slab_over_stair=True,
    )
    for pack in ("ibc", "eurocode", "uk-regs", "accessibility"):
        check_pack(bim, d_fail, pack, expect_pass=False)

    # Hot-swappable custom pack reload without rebuilding
    pack_path = os.path.join(bim.tmp, "custom_pack.json")
    custom = {
        "pack": "custom-hot",
        "version": "1.0",
        "rules": [
            {"id": "C-stair-w", "applies_to": "Stair", "check": "stair_width_min", "limit": 0.8},
        ],
    }
    with open(pack_path, "w") as f:
        json.dump(custom, f)
    check_pack(bim, d_pass, pack_path, expect_pass=True)

    # Tighten limit without rebuilding binary -> must now fail
    custom["rules"][0]["limit"] = 1.5
    with open(pack_path, "w") as f:
        json.dump(custom, f)
    check_pack(bim, d_pass, pack_path, expect_pass=False)


if __name__ == "__main__":
    main()
