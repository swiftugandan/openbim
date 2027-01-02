"""T9.2 oracle: parametric 3D fenestration. Usage: python -I check.py <bim>"""
import json
import math
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import *  # noqa: E402,F401,F403
import numpy as np  # noqa: E402

T = 0.2            # wall thickness -> wall band y in [-0.1, 0.1]
BAND = T / 2
FW = 0.06          # frame_width
SILL_P = 0.08


def mat(eid, name, colour, **kw):
    return create(eid, "Material", {"name": name, "base_color": colour, **kw})


def glazing_area(prim):
    """Projected (x-z) area of a transmissive slab = half the area of its +-y facing triangles."""
    tot = 0.0
    for tri in prim.f:
        a, b_, c = prim.v[tri]
        n = np.cross(b_ - a, c - a)
        ar = np.linalg.norm(n) / 2
        if ar > 0 and abs(n[1]) / (2 * ar) > 0.999:
            tot += ar
    return tot / 2


def n_components(prims):
    return sum(len(components(p)) for p in prims)


def main():
    b = Bim(sys.argv[1])
    ops = [create("L1", "Level", {"elevation": 0.0}),
           mat("MW", "wall", "#c8b9a0"), mat("MF", "frame", "#222831", roughness=0.4),
           mat("ML", "leaf", "#8b5a2b", roughness=0.6), mat("MG", "glass", "#a8d8ff", transmission=0.85, roughness=0.05),
           mat("MM", "mullion", "#9aa0a6", metallic=1.0, roughness=0.3),
           create("WT", "WallType", {"layer_thickness": [T], "layer_material": [ref("MW")]}),
           create("W1", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 10, "y2": 0, "height": 3.0, "type": ref("WT")})]
    door = lambda i, off, angle, swing: create(i, "Opening", {
        "host": ref("W1"), "kind": "door", "offset": off, "sill": 0.0, "width": 0.9, "height": 2.1, "frame_width": FW, "frame_depth": 0.1,
        "swing": swing, "open_angle": angle, "frame_material": ref("MF"), "leaf_material": ref("ML")})
    win = lambda i, off, mx, my: create(i, "Opening", {
        "host": ref("W1"), "kind": "window", "offset": off, "sill": 0.9, "width": 1.2, "height": 1.2, "frame_width": FW, "frame_depth": 0.1,
        "sill_projection": SILL_P, "casement_sash": False, "mullions_x": mx, "mullions_y": my, "frame_material": ref("MF"), "glass_material": ref("MG")})
    ops += [door("D0", 0.5, 0.0, "left_in"), door("D1", 2.0, 1.0, "left_in"), door("D2", 3.5, 1.0, "left_out"),
            win("N0", 5.0, 0, 0), win("N1", 6.5, 1, 1), win("N2", 8.2, 2, 0),
            create("CW", "CurtainWall", {"level": ref("L1"), "x1": 0, "y1": 6, "x2": 3, "y2": 6, "height": 3.0, "u_spacing": 1.5, "v_spacing": 1.0,
                                         "mullion_width": 0.05, "mullion_depth": 0.1, "panel_thickness": 0.02,
                                         "mullion_material": ref("MM"), "glass_material": ref("MG")})]
    # MEP pipes along y: through N0 glass and through the D0 frame jamb
    pipes = {"PN": (5.3, 1.5), "PJ": (0.53, 1.0)}
    ops += [create("SYS", "MepSystem", {"name": "cw", "service": "cold_water", "medium": "water", "density": 1000, "viscosity": 0.001})]
    for n, (x, z) in pipes.items():
        ops += [create(n + "a", "Port", {"system": ref("SYS"), "x": x, "y": -1.0, "z": z, "kind": "source", "pressure": 3e5}),
                create(n + "b", "Port", {"system": ref("SYS"), "x": x, "y": 1.0, "z": z, "kind": "sink", "flow": 1e-4}),
                create(n, "Segment", {"from": ref(n + "a"), "to": ref(n + "b"), "shape": "round", "diameter": 0.04, "roughness": 1e-5})]
    d = b.project("p")
    b.apply(d, ops_doc(*ops))
    sc = b.export_gltf(d)
    wall = solid(sc.need("W1")[0])
    assert_closed("W1", sc.need("W1")[0])

    # ---- every opening: non-empty element, closed sub-solids, zero overlap with the host wall, void is open
    for o in ("D0", "D1", "D2", "N0", "N1", "N2"):
        prims = sc.need(o)[0]
        n = assert_closed(o, prims)
        ov = isect_vol(solid(prims), wall)
        if ov > 1e-7:
            fail(f"{o}: element overlaps its host wall by volume {ov}")
    x0 = {"D0": 0.5, "D1": 2.0, "D2": 3.5, "N0": 5.0, "N1": 6.5, "N2": 8.2}

    # ---- doors: frame / threshold / leaf / handle, >= 3 distinct materials, leaf rotation by open_angle
    for o in ("D0", "D1", "D2"):
        prims = sc.need(o)[0]
        cols = {tuple(round(c, 3) for c in p.mat["base"]) for p in prims}
        if len(cols) < 3:
            fail(f"{o}: a door needs >= 3 distinct materials (frame, leaf, hardware); got {len(cols)}")
        if n_components(prims) < 4:
            fail(f"{o}: expected >= 4 closed sub-solids (jamb frame, threshold, leaf, handle), got {n_components(prims)}")
        if not any(abs(p.mat["base"][0] - p.mat["base"][2]) > 0 and p.mat["base"][0] > p.mat["base"][2] for p in prims):
            fail(f"{o}: leaf_material (brown) is absent from the door")
        lo, hi = sc.bbox(o)
        if lo[0] < x0[o] - 1e-3 or hi[0] > x0[o] + 0.9 + 1e-3 or lo[2] < -1e-3 or hi[2] > 2.1 + 1e-3:
            fail(f"{o}: door bbox {lo} {hi} escapes its 0.9 x 2.1 opening envelope")
    lo0, hi0 = sc.bbox("D0")
    if max(hi0[1], -lo0[1]) > BAND + 1e-6:
        fail("D0 (closed): leaf must be recessed inside the wall thickness")
    ext = {}
    for o in ("D1", "D2"):
        lo, hi = sc.bbox(o)
        ext[o] = (hi[1] - BAND, -BAND - lo[1])  # protrusion to +y / -y
        big, small = max(ext[o]), min(ext[o])
        if big < 0.4 or small > 1e-6:
            fail(f"{o}: a leaf open by 1.0 rad should swing to exactly one side by >= 0.4 m; got +y {ext[o][0]:.3f} -y {ext[o][1]:.3f}")
    if (ext["D1"][0] > ext["D1"][1]) == (ext["D2"][0] > ext["D2"][1]):
        fail("D1 (left_in) and D2 (left_out) swing to the same side of the wall")

    # ---- windows: outer frame, projecting external sill, recessed glazing, mullions
    clear = (1.2 - 2 * FW) ** 2
    for o, (mx, my) in {"N0": (0, 0), "N1": (1, 1), "N2": (2, 0)}.items():
        prims = sc.need(o)[0]
        gl = [p for p in prims if p.mat["trans"] > 0]
        op = [p for p in prims if p.mat["trans"] <= 0]
        if not gl or not op:
            fail(f"{o}: needs both transmissive glazing and opaque frame primitives")
        if len({tuple(round(c, 3) for c in p.mat["base"]) for p in prims}) < 2:
            fail(f"{o}: frame and glass share one colour")
        lo, hi = sc.bbox(o)
        prot = (hi[1] - BAND, -BAND - lo[1])
        if abs(max(prot) - SILL_P) > 5e-3 or min(prot) > 1e-6:
            fail(f"{o}: expected a sill projecting {SILL_P} m on the exterior side only; got +y {prot[0]:.4f} -y {prot[1]:.4f}")
        glo = np.vstack([p.v for p in gl])
        if glo[:, 1].min() < -BAND - 1e-6 or glo[:, 1].max() > BAND + 1e-6:
            fail(f"{o}: glazing pane is not recessed inside the wall thickness")
        ncomp = n_components(gl)
        ga = sum(glazing_area(p) for p in gl)
        if mx == 0 and my == 0:
            close(ga, clear, 1e-3, f"{o}: glazing area = clear opening minus frame", 1e-6)
            if ncomp != 1:
                fail(f"{o}: unmullioned window should have 1 glazing pane, got {ncomp}")
        else:
            want = (mx + 1) * (my + 1)
            if ncomp != want:
                fail(f"{o}: mullions_x={mx}, mullions_y={my} should yield {want} panes, got {ncomp}")
            if not (0.6 * clear < ga < clear - 1e-4):
                fail(f"{o}: mullioned glazing area {ga:.4f} must be in (0.6, 1) x clear-minus-frame {clear:.4f}")
            if n_components(op) < 1 + mx + my:
                fail(f"{o}: expected frame + {mx + my} mullion solids")

    # ---- curtain wall: distinct mullion vs glass materials, panel count, glazing area
    prims = sc.need("CW")[0]
    gl = [p for p in prims if p.mat["trans"] > 0]
    mu = [p for p in prims if p.mat["trans"] <= 0]
    if not gl or not mu:
        fail("CW: needs transmissive glass and opaque mullion primitives")
    if not any(p.mat["metal"] > 0.9 for p in mu):
        fail("CW: mullion_material (metallic) not applied to mullions")
    if not any(abs(p.mat["trans"] - 0.85) < 1e-3 for p in gl):
        fail("CW: glass_material transmission 0.85 not applied to glass panels")
    assert_closed("CW", prims)
    if n_components(gl) != 6:
        fail(f"CW: 3 m x 3 m at 1.5 x 1.0 m spacing should have 6 glass panels, got {n_components(gl)}")
    ga = sum(glazing_area(p) for p in gl)
    if not (0.8 * 9 < ga < 9.0):
        fail(f"CW: total glass area {ga:.3f} should lie in (7.2, 9.0) m2 (grid area minus mullions)")

    # ---- clash
    r = b.run(["clash", d, "--json"], ok=(1,))
    pairs = {frozenset((h["a"], h["b"])) for h in json.loads(r.stdout)["hard"]}
    for o in ("D0", "D1", "D2", "N0", "N1", "N2"):
        if frozenset((o, "W1")) in pairs:
            fail(f"bim clash reports the excluded pair (Opening {o}, host W1)")
    for p, o in (("PN", "N0"), ("PJ", "D0")):
        if frozenset((p, o)) not in pairs:
            fail(f"bim clash missed ({p}, {o}): pipe through window glass / door frame; got {sorted(map(sorted, pairs))}")
    print("T9.2 check: ok")


main()
