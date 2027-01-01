"""T9.3 oracle: gable walls, mitred roofs, stairs, railings. Usage: python -I check.py <bim>"""
import json
import math
import os
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import *  # noqa: E402,F401,F403

T = 0.2
B, S, RT = 2.5, 0.5, 0.15     # gable/hip roof: underside at eave, rise/run, vertical thickness


def plane(pid, roof, boundary, slope, angle, thickness, base):
    return create(pid, "RoofPlane", {"roof": ref(roof), "boundary": boundary, "slope": slope, "angle": angle, "thickness": thickness, "base": base})


def main():
    b = Bim(sys.argv[1])
    ops = [create("L1", "Level", {"elevation": 0.0}), create("L2", "Level", {"elevation": 2.8}),
           create("MB", "Material", {"name": "brick", "conductivity": 0.7, "base_color": "#a0522d", "hatch_pattern": "brick"}),
           create("MI", "Material", {"name": "insulation", "conductivity": 0.04, "base_color": "#e8d26a", "hatch_pattern": "insulation"}),
           create("MR", "Material", {"name": "steel", "base_color": "#808890", "metallic": 1.0, "roughness": 0.3}),
           create("WTy", "WallType", {"layer_thickness": [0.1, 0.1], "layer_material": [ref("MB"), ref("MI")]}),
           # ---- gable: two planes meeting at a ridge along y at x=3
           create("R", "Roof", {"level": ref("L1"), "fascia_depth": 0.0, "soffit_width": 0.0, "gutter": False}),
           plane("RPA", "R", [0, -1, 3, -1, 3, 11, 0, 11], S, 0.0, RT, B),
           plane("RPB", "R", [6, -1, 6, 11, 3, 11, 3, -1], S, math.pi, RT, B)]
    for wid, y in (("WG", 0), ("WG0", 5), ("WG2", 10)):
        ops.append(create(wid, "Wall", {"level": ref("L1"), "x1": 0, "y1": y, "x2": 6, "y2": y, "height": 5.0, "type": ref("WTy"), "top_attach": [ref("R")]}))
    ops += [create("WF", "Wall", {"level": ref("L1"), "x1": 0, "y1": 20, "x2": 6, "y2": 20, "height": 3.0, "type": ref("WTy")}),
            create("NG", "Opening", {"host": ref("WG"), "kind": "window", "offset": 1.0, "sill": 1.0, "width": 1.0, "height": 1.0}),
            create("OP", "Opening", {"host": ref("WG2"), "kind": "window", "offset": 0.2, "sill": 2.0, "width": 0.8, "height": 1.0}),
            # ---- hip (min envelope) and valley (max envelope) roofs, full-rectangle planes
            create("RH", "Roof", {"level": ref("L1"), "fascia_depth": 0.0, "soffit_width": 0.0, "gutter": False}),
            plane("HW", "RH", [30, 0, 34, 0, 34, 4, 30, 4], S, 0.0, RT, B),
            plane("HE", "RH", [34, 4, 30, 4, 30, 0, 34, 0], S, math.pi, RT, B),
            plane("HS", "RH", [30, 0, 34, 0, 34, 4, 30, 4], S, math.pi / 2, RT, B),
            plane("HN", "RH", [30, 4, 30, 0, 34, 0, 34, 4], S, -math.pi / 2, RT, B),
            create("RV", "Roof", {"level": ref("L1"), "fascia_depth": 0.0, "soffit_width": 0.0, "gutter": False}),
            plane("VA", "RV", [40, 0, 44, 0, 44, 4, 40, 4], S, math.pi, RT, B + 2 * S),
            plane("VB", "RV", [44, 0, 44, 4, 40, 4, 40, 0], S, 0.0, RT, B + 2 * S),
            # ---- eave furniture: plain vs fascia + soffit + gutter
            create("RP", "Roof", {"level": ref("L1"), "fascia_depth": 0.0, "soffit_width": 0.0, "gutter": False}),
            plane("SP", "RP", [50, 0, 54, 0, 54, 4, 50, 4], 0.3, 0.0, RT, 3.0),
            create("RF", "Roof", {"level": ref("L1"), "fascia_depth": 0.2, "soffit_width": 0.3, "gutter": True}),
            plane("SF", "RF", [60, 0, 64, 0, 64, 4, 60, 4], 0.3, 0.0, RT, 3.0)]
    # ---- stairs: two flights + landing; and three single-flight structures
    ops += [create("ST1", "Stair", {"base": ref("L1"), "top": ref("L2"), "structure": "waist_slab", "waist_thickness": 0.18}),
            create("F1", "StairFlight", {"stair": ref("ST1"), "x": 10, "y": 0, "angle": 0.0, "width": 1.0, "riser_count": 8, "tread": 0.28}),
            create("LND", "StairLanding", {"stair": ref("ST1"), "boundary": [12.2, -0.5, 13.4, -0.5, 13.4, 0.5, 12.2, 0.5], "elevation": 1.4, "thickness": 0.2}),
            create("F2", "StairFlight", {"stair": ref("ST1"), "x": 13.4, "y": 0, "z": 1.4, "angle": 0.0, "width": 1.0, "riser_count": 8, "tread": 0.28}),
            create("RL2", "Railing", {"stair": ref("ST1"), "side": "both", "height": 1.0, "material": ref("MR")})]
    for sid, struct, x in (("SA", "waist_slab", 20), ("SB", "open_riser", 30), ("SC", "solid", 40)):
        ops += [create(sid, "Stair", {"base": ref("L1"), "top": ref("L2"), "structure": struct, "waist_thickness": 0.18}),
                create("F" + sid, "StairFlight", {"stair": ref(sid), "x": x, "y": 20, "angle": 0.0, "width": 1.0, "riser_count": 16, "tread": 0.28})]
    ops += [create("RL1", "Railing", {"level": ref("L1"), "path": [70, 0, 0, 74, 0, 0], "height": 1.0, "post_spacing": 1.2, "rail_radius": 0.025, "material": ref("MR")})]
    d = b.project("p")
    b.apply(d, ops_doc(*ops))

    diag_text = ""
    r = b.run(["solve", d, "--trade", "arch", "--json"], ok=(0, 1))
    diag_text += r.stdout + r.stderr
    solve = json.loads(r.stdout)
    r = b.run(["export", d, "--format", "gltf", "--out", os.path.join(b.tmp, "p.gltf")], ok=(0, 1))
    diag_text += r.stdout + r.stderr
    if r.returncode != 0:
        fail(f"bim export failed with a roof-piercing opening present (must emit a diagnostic, not fail): {r.stderr[:300]}")
    sc = load_gltf(os.path.join(b.tmp, "p.gltf"))
    diag_text += b.run(["validate", d, "--json"], ok=(0, 1, 2)).stdout

    # ---- gable walls vs closed form
    walls = {w["id"]: w for w in solve["walls"]}
    area_plain = 6 * B + 0.5 * 6 * (3 * S)          # 15 + 4.5
    tol = 1e-6
    for wid, area in (("WG0", area_plain), ("WG", area_plain - 1.0)):
        close(walls[wid]["volume"], area * T, tol, f"{wid} volume (pentagon closed form x thickness)", 1e-9)
        close(walls[wid]["side_area"], area, tol, f"{wid} side_area", 1e-9)
        ls = walls[wid]["layers"]
        close(sum(l["volume"] for l in ls), walls[wid]["volume"], 1e-12, f"{wid} sum(layer volumes)", 1e-9)
        for l in ls:
            close(l["volume"], area * 0.1, tol, f"{wid} layer {l.get('material')} volume", 1e-9)
    if abs(walls["WG0"]["u_value"] - walls["WF"]["u_value"]) > 1e-9:
        fail(f"top_attach changed the U-value: {walls['WG0']['u_value']} vs flat wall {walls['WF']['u_value']}")
    for wid in ("WG", "WG0", "WG2"):
        assert_closed(wid, sc.need(wid)[0])
    for wid, area in (("WG0", area_plain), ("WG", area_plain - 1.0)):
        close(volume(sc.need(wid)[0]), area * T, 2e-5, f"glTF {wid} volume")
    lo, hi = sc.bbox("WG0")
    close(hi[2], B + 3 * S, 1e-4, "WG0 ridge height", 1e-6)
    if abs(lo[2]) > 1e-6:
        fail(f"WG0 base should be at z=0, got {lo[2]}")
    # clipped wall must follow z_top(x) = B + S*min(x, 6-x): sample the top of the mesh
    v = sc.verts("WG0")
    for x in (0.0, 1.5, 3.0, 4.5, 6.0):
        col = v[abs(v[:, 0] - x) < 1e-6]
        if len(col) and abs(col[:, 2].max() - (B + S * min(x, 6 - x))) > 1e-4:
            fail(f"WG0 top at x={x}: {col[:, 2].max()}, want {B + S * min(x, 6 - x)}")
    if not re.search(r"(?i)diagnos|pierc|exceed", diag_text):
        fail("no diagnostic emitted (solve/export/validate output) for Opening OP whose top pierces the roof underside")

    # ---- roofs: mitred planes partition the footprint; zero overlap with each other and with the clipped walls
    def planes(*ids):
        return [solid(sc.need(i)[0]) for i in ids]
    def total(ids, what, area):
        ms = planes(*ids)
        for i, i_id in enumerate(ids):
            assert_closed(i_id, sc.need(i_id)[0])
            for j in range(i):
                ov = isect_vol(ms[i], ms[j])
                if ov > 1e-6:
                    fail(f"{what}: planes {ids[j]} and {i_id} overlap by {ov} (mitre not applied)")
        close(sum(m.volume() for m in ms), area * RT, 1e-3, f"{what}: total volume = footprint area x vertical thickness", 1e-6)
        return ms
    gab = total(["RPA", "RPB"], "gable roof", 6 * 12)
    total(["HW", "HE", "HS", "HN"], "hip roof", 16)
    total(["VA", "VB"], "valley roof", 16)
    hi_hip = max(sc.bbox(i)[1][2] for i in ("HW", "HE", "HS", "HN"))
    close(hi_hip, B + 2 * S + RT, 1e-4, "hip apex height (underside B + 2S + thickness)", 1e-6)
    lo_v = min(sc.bbox(i)[0][2] for i in ("VA", "VB"))
    close(lo_v, B, 1e-4, "valley floor height", 1e-6)
    for wid in ("WG", "WG0", "WG2"):
        wm = solid(sc.need(wid)[0])
        for m, pid in zip(gab, ("RPA", "RPB")):
            ov = isect_vol(wm, m)
            if ov > 1e-6:
                fail(f"wall {wid} overlaps roof plane {pid} by {ov}")

    plain, fasc = sc.need("SP")[0], sc.need("SF")[0]
    assert_closed("SF", fasc)
    close(volume(plain), 16 * RT, 1e-3, "plain shed roof volume", 1e-6)
    lp, hp = sc.bbox("SP")
    lf, hf = sc.bbox("SF")
    if volume(fasc) < 16 * RT + 1e-3:
        fail("fascia_depth/soffit_width/gutter added no geometry to the roof")
    if lf[2] > lp[2] - 0.05:
        fail(f"fascia board (depth 0.2) should hang below the eave underside: zmin {lf[2]} vs plain {lp[2]}")
    if lf[0] > 60 + 1e-6 or hf[0] < 64 - 1e-6 or lf[1] > 0 + 1e-6 or hf[1] < 4 - 1e-6:
        fail("roof with fascia/soffit/gutter must still cover its footprint")

    # ---- stairs
    rh = 2.8 / 16
    f1, f2, ln = sc.bbox("F1"), sc.bbox("F2"), sc.bbox("LND")
    for i in ("F1", "F2", "LND"):
        assert_closed(i, sc.need(i)[0])
    if not any(abs(f1[1][2] - k * rh) < 2e-3 for k in (7, 8)):
        fail(f"F1 top z {f1[1][2]} should be 7 or 8 risers ({7 * rh}, {8 * rh}) above the base")
    close(ln[1][2], 1.4, 1e-6, "landing top surface z", 1e-6)
    close(ln[0][2], 1.2, 1e-6, "landing underside z (thickness 0.2 downward)", 1e-6)
    if not any(abs(f2[1][2] - (1.4 + k * rh)) < 2e-3 for k in (7, 8)):
        fail(f"F2 top z {f2[1][2]} should be 7 or 8 risers above the landing (2.625 / 2.8)")
    if f2[0][2] < 1.4 - 0.3:
        fail(f"F2 descends below the landing level: zmin {f2[0][2]}")
    if abs(ln[0][0] - f1[1][0]) > 0.3 or abs(f2[0][0] - ln[1][0]) > 0.3:
        fail(f"flights are not continuous with the landing in plan: F1 xmax {f1[1][0]}, landing x [{ln[0][0]}, {ln[1][0]}], F2 xmin {f2[0][0]}")
    s1, s2, sl = (solid(sc.need(i)[0]) for i in ("F1", "F2", "LND"))
    for (a, an), (c, cn) in (((s1, "F1"), (sl, "LND")), ((sl, "LND"), (s2, "F2")), ((s1, "F1"), (s2, "F2"))):
        if isect_vol(a, c) > 1e-6:
            fail(f"{an} overlaps {cn}")
    vol = {}
    for sid in ("SA", "SB", "SC"):
        assert_closed("F" + sid, sc.need("F" + sid)[0])
        vol[sid] = volume(sc.need("F" + sid)[0])
    if not (vol["SC"] > vol["SA"] and vol["SC"] > vol["SB"]):
        fail(f"solid stair must be the largest: waist {vol['SA']:.4f}, open_riser {vol['SB']:.4f}, solid {vol['SC']:.4f}")
    if abs(vol["SA"] - vol["SB"]) < 1e-4 or abs(vol["SA"] - vol["SC"]) < 1e-4:
        fail(f"stair structures are not geometrically distinct: {vol}")
    cands = [1.0 * 0.28 * rh * k * (k + 1) / 2 for k in (15, 16)]
    if not any(abs(vol["SC"] - c) < 2e-3 * c for c in cands):
        fail(f"solid flight volume {vol['SC']:.4f} matches neither closed form {cands}")

    # ---- railings
    assert_closed("RL1", sc.need("RL1")[0])
    n = sum(len(components(p)) for p in sc.need("RL1")[0])
    if n < 6:
        fail(f"RL1: 4 m at post_spacing 1.2 needs >= 5 posts + handrail = 6 solids, got {n}")
    lo, hi = sc.bbox("RL1")
    if not (3.95 <= hi[0] - lo[0] <= 4.15) or not (0.95 <= hi[2] <= 1.07) or lo[2] < -1e-3:
        fail(f"RL1 extents wrong: {lo} {hi} (path 4 m long, height 1.0)")
    assert_closed("RL2", sc.need("RL2")[0])
    lo, hi = sc.bbox("RL2")
    if lo[0] > 10.2 or hi[0] < 14.9 or lo[1] > -0.4 or hi[1] < 0.4 or not (3.3 <= hi[2] <= 3.9):
        fail(f"RL2 (stair railing, both sides) does not follow the flights: bbox {lo} {hi}")
    print("T9.3 check: ok")


main()
