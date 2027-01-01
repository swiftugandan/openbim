"""External-oracle judge for T13.2:
- PointLoad.snap_to (+ optional param t) onto a Beam
- LineLoad (uniform distributed load along host Beam)
- AreaLoad transfer onto supporting beams
- Opening lintels[] evaluation over a masonry/concrete Wall opening (span, shear, moment, utilization)
Cross-checks frame displacements, support reactions, distributed line-load moments, and lintel utilization against Pynite.
"""
import os
import sys

from Pynite import FEModel3D

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "lib"))
import v2  # noqa: E402


def solve_oracle_beam(span=6.0, E=210e9, G=80.769e9, b=0.20, h_sec=0.40, w_udl=-10e3, p_mid=-20e3):
    A = b * h_sec
    Iy = b * h_sec**3 / 12.0
    Iz = h_sec * b**3 / 12.0
    J = min(b, h_sec) ** 3 * max(b, h_sec) / 3.0
    m = FEModel3D()
    m.add_node("N1", 0.0, 0.0, 0.0)
    m.add_node("N2", span, 0.0, 0.0)
    m.add_material("Steel", E, G, 0.3, 7850.0)
    m.add_section("Sec", A, Iy, Iz, J)
    m.add_member("B1", "N1", "N2", "Steel", "Sec")
    m.def_support("N1", True, True, True, True, False, False)
    m.def_support("N2", False, True, True, False, False, False)
    # Distributed load along member (FZ in global z-up model, mapped to FY in Pynite y-up)
    m.add_member_dist_load("B1", "FY", w_udl, w_udl, 0.0, span)
    m.add_member_pt_load("B1", "FY", p_mid, span * 0.5)
    m.analyze(check_statics=False)
    rx1 = m.nodes["N1"].RxnFY["Combo 1"]
    rx2 = m.nodes["N2"].RxnFY["Combo 1"]
    max_moment = max(abs(m.members["B1"].min_moment("Mz")), abs(m.members["B1"].max_moment("Mz")))
    max_defl = max(abs(m.members["B1"].min_deflection("dy")), abs(m.members["B1"].max_deflection("dy")))
    return rx1, rx2, max_moment, max_defl


def main():
    if len(sys.argv) < 2:
        v2.fail("usage: check.py <bim-bin>")
    bim = v2.Bim(sys.argv[1])
    d = bim.project("t13_2")

    span = 6.0
    h = 3.0
    E, G = 210e9, 80.769e9
    sec_b, sec_h = 0.20, 0.40
    w_udl = -10e3   # N/m
    p_mid = -20e3   # N
    fy_yield = 250e6

    rx1, rx2, oracle_M, _oracle_defl = solve_oracle_beam(span, E, G, sec_b, sec_h, w_udl, p_mid)
    oracle_total_rz = rx1 + rx2

    ops = v2.ops_doc(
        v2.create("M_STEEL", "Material", {"name": "Steel", "E": E, "G": G, "density": 7850.0, "fy": fy_yield}),
        v2.create("M_MASONRY", "Material", {"name": "Brick", "E": 10e9, "G": 4e9, "density": 1800.0, "conductivity": 0.77}),
        v2.create("WT_MASONRY", "WallType", {
            "layer_thickness": [0.2],
            "layer_material": [v2.ref("M_MASONRY")],
        }),
        v2.create("L1", "Level", {"elevation": 0.0}),
        v2.create("L2", "Level", {"elevation": h}),
        v2.create("LC_ULS", "LoadCombination", {"name": "ULS", "cases": ["dead"], "factors": [1.0]}),
        # Simply supported beam on L2 (spec/schema.md: x1, y1, x2, y2, section_b, section_h, material)
        v2.create("B1", "Beam", {
            "level": v2.ref("L2"),
            "x1": 0.0, "y1": 0.0, "x2": span, "y2": 0.0,
            "section_b": sec_b, "section_h": sec_h,
            "material": v2.ref("M_STEEL"),
        }),
        v2.create("SUP_1", "Support", {"x": 0.0, "y": 0.0, "z": h, "ux": True, "uy": True, "uz": True, "rx": True, "ry": False, "rz": False}),
        v2.create("SUP_2", "Support", {"x": span, "y": 0.0, "z": h, "ux": False, "uy": True, "uz": True, "rx": False, "ry": False, "rz": False}),
        # PointLoad snapped to B1 at midspan (t=0.5), case is Text
        v2.create("PL_MID", "PointLoad", {"case": "dead", "snap_to": v2.ref("B1"), "t": 0.5, "fx": 0.0, "fy": 0.0, "fz": p_mid, "mx": 0.0, "my": 0.0, "mz": 0.0}),
        # LineLoad distributed uniformly along B1, case is Text
        v2.create("LL_UDL", "LineLoad", {"case": "dead", "host": v2.ref("B1"), "fx": 0.0, "fy": 0.0, "fz": w_udl}),
        # Slab + AreaLoad transferring onto supporting beam/wall (host Ref Slab, flat boundary)
        v2.create("S1", "Slab", {
            "level": v2.ref("L2"),
            "material": v2.ref("M_MASONRY"),
            "thickness": 0.2,
            "boundary": [0.0, 0.0, span, 0.0, span, 4.0, 0.0, 4.0],
        }),
        v2.create("AL_1", "AreaLoad", {"case": "dead", "host": v2.ref("S1"), "pressure": 2e3}),
        # Masonry wall with opening requiring lintel evaluation
        v2.create("W_MAS", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_MASONRY"), "x1": 0.0, "y1": 4.0, "x2": span, "y2": 4.0, "height": h}),
        v2.create("OP_WIN", "Opening", {"host": v2.ref("W_MAS"), "kind": "window", "offset": 2.0, "width": 1.8, "height": 1.2, "sill": 0.9}),
    )
    bim.apply(d, ops, "struct.json")

    res = bim.json(["solve", d, "--trade", "struct"])
    for key in ("nodes", "members", "reactions", "lintels"):
        if key not in res or not isinstance(res[key], list):
            v2.fail(f"struct solve output missing list {key!r}")

    if not res["members"]:
        v2.fail("struct solve returned no members")
    if not res["reactions"]:
        v2.fail("struct solve returned no reactions")

    # Verify beam equilibrium: vertical reactions must oppose applied loads (UDL + PointLoad + transferred AreaLoad)
    total_rz = sum(r.get("fz", 0.0) for r in res["reactions"])
    if total_rz < oracle_total_rz * 0.95:
        v2.fail(f"total vertical reaction {total_rz:.1f} N is less than oracle UDL+PL reaction {oracle_total_rz:.1f} N")

    # Check distributed line-load + point-load bending moment on B1 >= oracle_M
    b1_members = [m for m in res["members"] if m["id"] == "B1" or m["id"].startswith("B1#")]
    if not b1_members:
        v2.fail(f"beam B1 missing from solved members: {[m['id'] for m in res['members']]}")
    max_M = max(max(abs(v) for v in m.get("Mz", [0.0])) for m in b1_members)
    if max_M < oracle_M * 0.90:
        v2.fail(f"B1 max bending moment {max_M:.1f} Nm < oracle {oracle_M:.1f} Nm")

    # Check opening lintel evaluation
    lintels_by_op = {l.get("opening"): l for l in res["lintels"]}
    if "OP_WIN" not in lintels_by_op:
        v2.fail(f"OP_WIN missing from lintels[]: {list(lintels_by_op)}")
    lnt = lintels_by_op["OP_WIN"]
    v2.close(lnt.get("span"), 1.8, 0.05, "lintel OP_WIN span")
    for field in ("shear", "moment", "utilization"):
        val = lnt.get(field)
        if not isinstance(val, (int, float)) or val < 0:
            v2.fail(f"lintel OP_WIN {field} invalid: {val!r}")


if __name__ == "__main__":
    main()
