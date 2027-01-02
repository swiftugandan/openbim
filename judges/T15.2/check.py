"""T15.2 oracle judge: roof detailing & attic framing, glazed openings, supported stair landings
& return railing guards, solid-skirt Site terrain, clash exclusions & IFC4 export integrity."""
import json
import math
import os
import subprocess
import sys
import tempfile

import ifcopenshell
import ifcopenshell.geom
import numpy as np
import trimesh

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import load_gltf  # noqa: E402

REL = 1e-3
ABS = 1e-4


class Fail(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise Fail(msg)


def close(a, b, rel=REL, absol=ABS):
    return abs(a - b) <= max(rel * max(abs(a), abs(b)), absol)


def ref(eid):
    return {"ref": eid}


def run_bim(bim, args, expect_rc=0):
    r = subprocess.run([bim, *args], capture_output=True, text=True, timeout=90)
    if expect_rc is not None:
        need(
            r.returncode == expect_rc,
            f"bim {' '.join(args)} exited {r.returncode} (want {expect_rc}): {r.stderr[:400]}",
        )
    return r


def prim_trimesh(prim):
    return trimesh.Trimesh(vertices=np.asarray(prim.v, float), faces=np.asarray(prim.f, int), process=True)


def combined_trimesh(prims):
    verts = []
    faces = []
    offset = 0
    for p in prims:
        v = np.asarray(p.v, float)
        f = np.asarray(p.f, int)
        verts.append(v)
        faces.append(f + offset)
        offset += len(v)
    return trimesh.Trimesh(vertices=np.vstack(verts), faces=np.vstack(faces), process=True)


def check_watertight(name, prims):
    need(len(prims) > 0, f"{name}: no primitives")
    for idx, p in enumerate(prims):
        ptm = prim_trimesh(p)
        need(len(ptm.faces) > 0, f"{name}[{idx}]: empty primitive")
        need(ptm.is_watertight, f"{name}[{idx}]: primitive is not watertight/closed 2-manifold")
        need(ptm.volume > 1e-6, f"{name}[{idx}]: non-positive volume {ptm.volume}")
    verts, faces, offset = [], [], 0
    for p in prims:
        v = np.asarray(p.v, float)
        f = np.asarray(p.f, int)
        verts.append(v)
        faces.append(f + offset)
        offset += len(v)
    tm = trimesh.Trimesh(vertices=np.vstack(verts), faces=np.vstack(faces), process=False)
    need(tm.is_watertight, f"{name}: combined mesh (indexed) is not watertight/closed 2-manifold")
    need(tm.volume > 1e-6, f"{name}: non-positive combined volume {tm.volume}")
    return tm


def glazing_area_y(prims):
    tot = 0.0
    for p in prims:
        if p.mat["trans"] <= 0:
            continue
        v = np.asarray(p.v, float)
        for tri in p.f:
            a, b, c = v[tri]
            n = np.cross(b - a, c - a)
            ar = np.linalg.norm(n) / 2.0
            if ar > 0 and abs(n[1]) / (2.0 * ar) > 0.99:
                tot += ar
    return tot / 2.0


def build_ops():
    # Sloped terrain 3x3 grid over x in [-4, 24], y in [-4, 16] with gentle slope z = -0.3 + 0.02*x + 0.01*y.
    xs = [-4.0, 10.0, 24.0]
    ys = [-4.0, 6.0, 16.0]
    tverts = []
    for y in ys:
        for x in xs:
            z = -0.3 + 0.02 * x + 0.01 * y
            tverts.extend([x, y, z])
    ttris = []
    for j in range(2):
        for i in range(2):
            a = j * 3 + i
            b = a + 1
            c = a + 4
            d = a + 3
            ttris.extend([a, b, c, a, c, d])

    ops = [
        {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground Floor"}},
        {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "Roof Level"}},
        # Distinct materials for roof detailing, sills, lintels, grass, walls.
        {"op": "create", "id": "M_FASCIA", "kind": "Material", "props": {"name": "White Fascia", "base_color": "#f4f2ec"}},
        {"op": "create", "id": "M_SOFFIT", "kind": "Material", "props": {"name": "Cream Soffit", "base_color": "#e0d8c0"}},
        {"op": "create", "id": "M_GUTTER", "kind": "Material", "props": {"name": "Anthracite Gutter", "base_color": "#262c34", "metallic": 0.5}},
        {"op": "create", "id": "M_FRAME_TIMBER", "kind": "Material", "props": {"name": "Spruce Framing", "base_color": "#c89c62"}},
        {"op": "create", "id": "M_SILL", "kind": "Material", "props": {"name": "Bath Stone Sill", "base_color": "#d6ccb8"}},
        {"op": "create", "id": "M_LINTEL", "kind": "Material", "props": {"name": "Soldier Brick Lintel", "base_color": "#943a28"}},
        {"op": "create", "id": "M_WIN_FRAME", "kind": "Material", "props": {"name": "Slate Frame", "base_color": "#222933"}},
        {"op": "create", "id": "M_GLASS", "kind": "Material", "props": {"name": "Clear Glass", "base_color": "#b4dcff", "transmission": 0.85, "roughness": 0.05}},
        {"op": "create", "id": "M_LEAF", "kind": "Material", "props": {"name": "Oak Door", "base_color": "#7c4e28"}},
        {"op": "create", "id": "M_WALL", "kind": "Material", "props": {"name": "Masonry Wall", "base_color": "#b8b0a0", "join_priority": 500.0}},
        {"op": "create", "id": "M_GRASS", "kind": "Material", "props": {"name": "Lawn Grass", "base_color": "#3c7c32"}},
        {"op": "create", "id": "M_SLAB", "kind": "Material", "props": {"name": "Concrete Slab", "base_color": "#909498", "join_priority": 600.0}},
        {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.30], "layer_material": [ref("M_WALL")]}},
        # 1. Gable roof R_TRUSS with Fink trusses, bargeboards, ridge caps, downpipes, custom materials, attached walls.
        {"op": "create", "id": "R_TRUSS", "kind": "Roof", "props": {
            "level": ref("L1"), "fascia_depth": 0.20, "bargeboard_depth": 0.20, "soffit_width": 0.30,
            "gutter": True, "ridge_cap": True, "downpipe": True,
            "fascia_material": ref("M_FASCIA"), "soffit_material": ref("M_SOFFIT"),
            "gutter_material": ref("M_GUTTER"), "framing": "trusses",
            "rafter_spacing": 0.60, "rafter_depth": 0.15, "framing_material": ref("M_FRAME_TIMBER"),
        }},
        {"op": "create", "id": "RP_TS", "kind": "RoofPlane", "props": {
            "roof": ref("R_TRUSS"), "boundary": [0.0, 0.0, 8.0, 0.0, 8.0, 3.0, 0.0, 3.0],
            "slope": 0.5, "angle": math.pi / 2.0, "thickness": 0.25, "base": 0.0,
        }},
        {"op": "create", "id": "RP_TN", "kind": "RoofPlane", "props": {
            "roof": ref("R_TRUSS"), "boundary": [0.0, 3.0, 8.0, 3.0, 8.0, 6.0, 0.0, 6.0],
            "slope": 0.5, "angle": -math.pi / 2.0, "thickness": 0.25, "base": 1.5,
        }},
        # Gable walls inset from roof verge (x=0.5 and x=7.5), attached to R_TRUSS.
        {"op": "create", "id": "W_GW", "kind": "Wall", "props": {
            "level": ref("L0"), "x1": 0.5, "y1": 0.5, "x2": 0.5, "y2": 5.5, "height": 6.0,
            "type": ref("WT"), "top_attach": [ref("R_TRUSS")],
        }},
        {"op": "create", "id": "W_GE", "kind": "Wall", "props": {
            "level": ref("L0"), "x1": 7.5, "y1": 5.5, "x2": 7.5, "y2": 0.5, "height": 6.0,
            "type": ref("WT"), "top_attach": [ref("R_TRUSS")],
        }},
        # 2. Gable roof R_RAF with rafters only (ridge_cap=False, downpipe=False).
        {"op": "create", "id": "R_RAF", "kind": "Roof", "props": {
            "level": ref("L1"), "fascia_depth": 0.20, "soffit_width": 0.0, "gutter": False,
            "ridge_cap": False, "downpipe": False, "framing": "rafters",
            "rafter_spacing": 0.60, "rafter_depth": 0.15, "framing_material": ref("M_FRAME_TIMBER"),
        }},
        {"op": "create", "id": "RP_RS", "kind": "RoofPlane", "props": {
            "roof": ref("R_RAF"), "boundary": [12.0, 0.0, 20.0, 0.0, 20.0, 3.0, 12.0, 3.0],
            "slope": 0.5, "angle": math.pi / 2.0, "thickness": 0.25, "base": 0.0,
        }},
        {"op": "create", "id": "RP_RN", "kind": "RoofPlane", "props": {
            "roof": ref("R_RAF"), "boundary": [12.0, 3.0, 20.0, 3.0, 20.0, 6.0, 12.0, 6.0],
            "slope": 0.5, "angle": -math.pi / 2.0, "thickness": 0.25, "base": 1.5,
        }},
        # 3. Hip roof RH testing eave-corner fascia/soffit/gutter mitres (zero overlaps!) + hip ridge caps.
        {"op": "create", "id": "RH", "kind": "Roof", "props": {
            "level": ref("L1"), "fascia_depth": 0.20, "soffit_width": 0.25, "gutter": True, "ridge_cap": True,
            "fascia_material": ref("M_FASCIA"), "soffit_material": ref("M_SOFFIT"), "gutter_material": ref("M_GUTTER"),
        }},
        {"op": "create", "id": "HW", "kind": "RoofPlane", "props": {
            "roof": ref("RH"), "boundary": [30.0, 0.0, 34.0, 0.0, 34.0, 4.0, 30.0, 4.0],
            "slope": 0.5, "angle": 0.0, "thickness": 0.20, "base": 0.0,
        }},
        {"op": "create", "id": "HE", "kind": "RoofPlane", "props": {
            "roof": ref("RH"), "boundary": [34.0, 4.0, 30.0, 4.0, 30.0, 0.0, 34.0, 0.0],
            "slope": 0.5, "angle": math.pi, "thickness": 0.20, "base": 0.0,
        }},
        {"op": "create", "id": "HS", "kind": "RoofPlane", "props": {
            "roof": ref("RH"), "boundary": [30.0, 0.0, 34.0, 0.0, 34.0, 4.0, 30.0, 4.0],
            "slope": 0.5, "angle": math.pi / 2.0, "thickness": 0.20, "base": 0.0,
        }},
        {"op": "create", "id": "HN", "kind": "RoofPlane", "props": {
            "roof": ref("RH"), "boundary": [30.0, 4.0, 30.0, 0.0, 34.0, 0.0, 34.0, 4.0],
            "slope": 0.5, "angle": -math.pi / 2.0, "thickness": 0.20, "base": 0.0,
        }},
        # 4. Facade wall W_OPEN (y=0, t=0.30 => y in [-0.15, +0.15]) hosting glazed doors & detailed windows.
        {"op": "create", "id": "W_OPEN", "kind": "Wall", "props": {
            "level": ref("L0"), "x1": 0.0, "y1": 10.0, "x2": 18.0, "y2": 10.0, "height": 3.0, "type": ref("WT"),
        }},
        {"op": "create", "id": "D_SOLID", "kind": "Opening", "props": {
            "host": ref("W_OPEN"), "kind": "door", "offset": 0.5, "sill": 0.0, "width": 0.9, "height": 2.1,
            "panel_style": "solid", "frame_material": ref("M_WIN_FRAME"), "leaf_material": ref("M_LEAF"),
        }},
        {"op": "create", "id": "D_HALF", "kind": "Opening", "props": {
            "host": ref("W_OPEN"), "kind": "door", "offset": 2.0, "sill": 0.0, "width": 0.9, "height": 2.1,
            "panel_style": "half_glazed", "glazing_ratio": 0.45,
            "frame_material": ref("M_WIN_FRAME"), "leaf_material": ref("M_LEAF"), "glass_material": ref("M_GLASS"),
        }},
        {"op": "create", "id": "D_FULL", "kind": "Opening", "props": {
            "host": ref("W_OPEN"), "kind": "door", "offset": 3.5, "sill": 0.0, "width": 0.9, "height": 2.1,
            "panel_style": "full_glazed",
            "frame_material": ref("M_WIN_FRAME"), "leaf_material": ref("M_LEAF"), "glass_material": ref("M_GLASS"),
        }},
        {"op": "create", "id": "D_FRENCH", "kind": "Opening", "props": {
            "host": ref("W_OPEN"), "kind": "door", "offset": 5.0, "sill": 0.0, "width": 1.6, "height": 2.1,
            "panel_style": "french", "glazing_ratio": 0.65, "swing": "double", "lintel": True,
            "lintel_height": 0.215, "lintel_material": ref("M_LINTEL"),
            "frame_material": ref("M_WIN_FRAME"), "leaf_material": ref("M_LEAF"), "glass_material": ref("M_GLASS"),
        }},
        {"op": "create", "id": "W_SASH", "kind": "Opening", "props": {
            "host": ref("W_OPEN"), "kind": "window", "offset": 8.0, "sill": 0.9, "width": 1.2, "height": 1.2,
            "frame_width": 0.06, "frame_depth": 0.14, "sill_projection": 0.08,
            "sill_material": ref("M_SILL"), "lintel": True, "lintel_height": 0.215,
            "lintel_material": ref("M_LINTEL"), "mullions_x": 1, "mullions_y": 1,
            "frame_material": ref("M_WIN_FRAME"), "glass_material": ref("M_GLASS"),
        }},
        {"op": "create", "id": "W_NOSASH", "kind": "Opening", "props": {
            "host": ref("W_OPEN"), "kind": "window", "offset": 10.5, "sill": 0.9, "width": 1.2, "height": 1.2,
            "frame_width": 0.06, "frame_depth": 0.14, "casement_sash": False, "sill_projection": 0.08,
            "sill_material": ref("M_SILL"), "mullions_x": 1, "mullions_y": 1,
            "frame_material": ref("M_WIN_FRAME"), "glass_material": ref("M_GLASS"),
        }},
        # 5. Three identical stairs testing StairLanding.support = cantilever / columns / wall_enclosure + return guards.
        {"op": "create", "id": "ST_CANT", "kind": "Stair", "props": {"base": ref("L0"), "top": ref("L1"), "structure": "waist_slab"}},
        {"op": "create", "id": "FL_C1", "kind": "StairFlight", "props": {
            "stair": ref("ST_CANT"), "x": 0.0, "y": 20.0, "angle": 0.0, "width": 1.0, "riser_count": 8, "tread": 0.28,
        }},
        {"op": "create", "id": "LND_CANT", "kind": "StairLanding", "props": {
            "stair": ref("ST_CANT"), "boundary": [2.24, 19.5, 3.44, 19.5, 3.44, 21.7, 2.24, 21.7],
            "elevation": 1.5, "thickness": 0.18, "support": "cantilever",
        }},
        {"op": "create", "id": "FL_C2", "kind": "StairFlight", "props": {
            "stair": ref("ST_CANT"), "x": 2.24, "y": 21.2, "z": 1.5, "angle": math.pi, "width": 1.0, "riser_count": 8, "tread": 0.28,
        }},
        {"op": "create", "id": "RL_ST", "kind": "Railing", "props": {"stair": ref("ST_CANT"), "side": "both", "height": 1.0}},
        {"op": "create", "id": "ST_COL", "kind": "Stair", "props": {"base": ref("L0"), "top": ref("L1"), "structure": "waist_slab"}},
        {"op": "create", "id": "LND_COL", "kind": "StairLanding", "props": {
            "stair": ref("ST_COL"), "boundary": [10.0, 19.5, 11.2, 19.5, 11.2, 21.7, 10.0, 21.7],
            "elevation": 1.5, "thickness": 0.18, "support": "columns",
        }},
        {"op": "create", "id": "ST_WALL", "kind": "Stair", "props": {"base": ref("L0"), "top": ref("L1"), "structure": "waist_slab"}},
        {"op": "create", "id": "LND_WALL", "kind": "StairLanding", "props": {
            "stair": ref("ST_WALL"), "boundary": [18.0, 19.5, 19.2, 19.5, 19.2, 21.7, 18.0, 21.7],
            "elevation": 1.5, "thickness": 0.18, "support": "wall_enclosure",
        }},
        # 6. Solid-skirt Site (default earth_depth = 1.5 m) + embedded foundation, slab & underground pipe.
        {"op": "create", "id": "SITE", "kind": "Site", "props": {
            "name": "Plot", "ground_elevation": 0.0, "material": ref("M_GRASS"),
            "terrain_vertices": tverts, "terrain_triangles": ttris,
        }},
        {"op": "create", "id": "F_STRIP", "kind": "Foundation", "props": {
            "kind": "strip", "host": ref("W_OPEN"), "width": 0.6, "depth": 0.25, "thickness": 0.5,
        }},
        {"op": "create", "id": "S_GND", "kind": "Slab", "props": {
            "level": ref("L0"), "boundary": [0.0, 10.15, 6.0, 10.15, 6.0, 14.0, 0.0, 14.0],
            "thickness": 0.25, "material": ref("M_SLAB"),
        }},
        {"op": "create", "id": "SYS_DR", "kind": "MepSystem", "props": {
            "name": "Drain", "service": "drainage", "medium": "water", "density": 1000.0, "viscosity": 0.001,
        }},
        {"op": "create", "id": "P_UG1", "kind": "Port", "props": {"system": ref("SYS_DR"), "x": 1.0, "y": 1.0, "z": -0.8, "kind": "source", "pressure": 10000.0}},
        {"op": "create", "id": "P_UG2", "kind": "Port", "props": {"system": ref("SYS_DR"), "x": 6.0, "y": 1.0, "z": -0.8, "kind": "sink", "flow": 1e-4}},
        {"op": "create", "id": "SEG_UG", "kind": "Segment", "props": {
            "from": ref("P_UG1"), "to": ref("P_UG2"), "shape": "round", "diameter": 0.11, "roughness": 1e-4,
        }},
    ]
    return {"schema": 3, "ops": ops}, tverts, ttris


def expected_skirt_volume(tverts, ttris, depth):
    pts = np.asarray(tverts, float).reshape((-1, 3))
    z_bot = pts[:, 2].min() - depth
    vol = 0.0
    for i in range(0, len(ttris), 3):
        a, b, c = pts[ttris[i]], pts[ttris[i + 1]], pts[ttris[i + 2]]
        ab = b[:2] - a[:2]
        ac = c[:2] - a[:2]
        area = abs(ab[0] * ac[1] - ab[1] * ac[0]) * 0.5
        avg_z = (a[2] + b[2] + c[2]) / 3.0
        vol += area * (avg_z - z_bot)
    return vol, z_bot


def main():
    bim = sys.argv[1]
    with tempfile.TemporaryDirectory() as tmp:
        p = os.path.join(tmp, "proj")
        ops_path = os.path.join(tmp, "ops.json")
        gltf_path = os.path.join(tmp, "model.gltf")
        ifc_path = os.path.join(tmp, "model.ifc")

        doc, tverts, ttris = build_ops()
        with open(ops_path, "w") as f:
            json.dump(doc, f)

        run_bim(bim, ["init", p])
        run_bim(bim, ["apply", p, ops_path])
        run_bim(bim, ["export", p, "--format", "gltf", "--out", gltf_path])
        sc = load_gltf(gltf_path)

        # ---- 1. Roof detailing & attic framing ----
        for eid in ("R_TRUSS", "RP_TS", "RP_TN", "R_RAF", "RP_RS", "RP_RN", "RH", "HW", "HE", "HS", "HN"):
            check_watertight(eid, sc.need(eid)[0])

        # Fascia strictly beneath roof covering (z_top <= thickness - 0.04) and honoring custom materials.
        rp_ts = sc.need("RP_TS")[0]
        fascia_prims = [pr for pr in rp_ts if pr.mat["base"][0] > 0.85 and pr.mat["base"][1] > 0.85]
        soffit_prims = [pr for pr in rp_ts if 0.65 < pr.mat["base"][0] < 0.85 and 0.60 < pr.mat["base"][1] < 0.80]
        gutter_prims = [pr for pr in rp_ts if pr.mat["metal"] > 0.4]
        need(fascia_prims, "RP_TS missing fascia_material (#f4f2ec)")
        need(soffit_prims, "RP_TS missing soffit_material (#e0d8c0)")
        need(gutter_prims, "RP_TS missing gutter_material (#262c34)")

        f_verts = np.vstack([pr.v for pr in fascia_prims])
        # Check fascia hangs below eave (z < 3.0) AND stays strictly beneath covering top along eave (y <= 0.03)
        eave_fv = f_verts[f_verts[:, 1] <= 0.03]
        need(len(eave_fv) > 0, "RP_TS fascia has no eave vertices")
        need(eave_fv[:, 2].min() <= 3.0 - 0.19, f"fascia depth wrong: min z={eave_fv[:, 2].min()}")
        need(eave_fv[:, 2].max() <= 3.0 + 0.25 - 0.039, f"fascia pokes into roof covering: max z={eave_fv[:, 2].max()}")
        # Bargeboards extend outside gable ends x < 0 and x > 8.
        need(f_verts[:, 0].min() <= -0.02 and f_verts[:, 0].max() >= 8.02,
             f"RP_TS missing mitred gable bargeboards: x range [{f_verts[:, 0].min()}, {f_verts[:, 0].max()}]")

        # Parent R_TRUSS has ridge_cap (strictly above z_top=4.75), downpipes (z_min == 0.0), and trusses.
        rt_prims = sc.need("R_TRUSS")[0]
        rr_prims = sc.need("R_RAF")[0]
        rt_tm = combined_trimesh(rt_prims)
        rr_tm = combined_trimesh(rr_prims)
        need(rt_tm.bounds[0][2] <= 0.01, f"R_TRUSS downpipe did not reach ground: z_min={rt_tm.bounds[0][2]}")
        need(rt_tm.bounds[1][2] >= 3.0 + 1.5 + 0.25 + 0.04, f"R_TRUSS ridge_cap missing above apex: z_max={rt_tm.bounds[1][2]}")
        need(rr_tm.bounds[1][2] < 3.0 + 1.5, f"R_RAF (ridge_cap=false, downpipe=false) leaked cap/pipe: z_max={rr_tm.bounds[1][2]}")

        # Framing 5 mm clearance check below roof underside + inside gable walls [0.65, 7.35].
        def check_framing_clearance(eid, x_min, x_max, y_ridge, z_eave, slope):
            prims = sc.need(eid)[0]
            fr = [pr for pr in prims if pr.mat["base"][0] > 0.45 and pr.mat["base"][1] > 0.25 and pr.mat["base"][0] > pr.mat["base"][2] * 2.0 and pr.mat["metal"] < 0.1]
            need(fr, f"{eid}: missing timber framing part")
            fv = np.vstack([pr.v for pr in fr])
            for vx, vy, vz in fv:
                z_under = z_eave + slope * min(abs(vy - 0.0), abs(6.0 - vy))
                if vy > y_ridge:
                    z_under = z_eave + slope * (6.0 - vy)
                else:
                    z_under = z_eave + slope * vy
                need(vz <= z_under - 0.005 + 1e-4, f"{eid}: framing vertex {(vx, vy, vz)} violates 5mm clearance (z_under={z_under})")
            need(fv[:, 0].min() >= x_min - 1e-4 and fv[:, 0].max() <= x_max + 1e-4,
                 f"{eid}: framing pokes through gable walls: x [{fv[:, 0].min():.4f}, {fv[:, 0].max():.4f}] vs [{x_min}, {x_max}]")
            return sum(prim_trimesh(pr).volume for pr in fr)

        vol_trusses = check_framing_clearance("R_TRUSS", 0.655, 7.345, 3.0, 3.0, 0.5)
        vol_rafters = check_framing_clearance("R_RAF", 12.0, 20.0, 3.0, 3.0, 0.5)
        need(vol_trusses > vol_rafters * 1.1, f"Fink trusses volume {vol_trusses:.4f} should exceed rafters {vol_rafters:.4f}")

        # ---- 2. Glazed Opening styles ----
        for eid in ("D_SOLID", "D_HALF", "D_FULL", "D_FRENCH", "W_SASH", "W_NOSASH"):
            check_watertight(eid, sc.need(eid)[0])

        ga_solid = glazing_area_y(sc.need("D_SOLID")[0])
        ga_half = glazing_area_y(sc.need("D_HALF")[0])
        ga_full = glazing_area_y(sc.need("D_FULL")[0])
        ga_french = glazing_area_y(sc.need("D_FRENCH")[0])
        need(ga_solid == 0.0, f"D_SOLID should have 0 glazing, got {ga_solid}")
        need(ga_half > 0.3, f"D_HALF missing transmissive glazing: {ga_half}")
        need(ga_full > ga_half * 1.1, f"D_FULL ({ga_full:.3f}) should have more glazing than D_HALF ({ga_half:.3f})")
        need(ga_french > ga_full * 1.2, f"double D_FRENCH ({ga_french:.3f}) should exceed single D_FULL ({ga_full:.3f})")

        # Window W_SASH: exterior-only sill projection, distinct interior window board, head lintel, sash < nosash glazing.
        ws_prims = sc.need("W_SASH")[0]
        wn_prims = sc.need("W_NOSASH")[0]
        lo_w, hi_w = sc.bbox("W_SASH")
        # Wall W_OPEN runs +x at y=10.0, t=0.30 -> exterior (-l = +y) ?? CHECK: u=(1,0), left=(0,1), -l = -y -> exterior y = 9.85, interior y = 10.15!
        need(close(lo_w[1], 10.0 - 0.15 - 0.08, 1e-3, 2e-3), f"W_SASH exterior sill projection wrong: lo_y={lo_w[1]}")
        need(hi_w[1] <= 10.0 + 0.15 + 1e-5, f"W_SASH interior window board projects outside wall: hi_y={hi_w[1]}")
        # Interior window board sits in y in [10.07, 10.15] (distinct material).
        has_board = any(np.asarray(pr.v)[:, 1].max() >= 10.149 and np.asarray(pr.v)[:, 1].min() >= 10.06 for pr in ws_prims if pr.mat["trans"] <= 0)
        need(has_board, "W_SASH missing interior window board")
        # Head lintel sits above opening top z = 0.9 + 1.2 = 2.1 up to 2.315.
        need(close(hi_w[2], 2.1 + 0.215, 1e-3, 2e-3), f"W_SASH missing head lintel height: hi_z={hi_w[2]}")
        need(glazing_area_y(ws_prims) < glazing_area_y(wn_prims) - 0.05,
             f"W_SASH glazing ({glazing_area_y(ws_prims):.3f}) should be smaller than W_NOSASH ({glazing_area_y(wn_prims):.3f})")

        # ---- 3. Supported StairLanding & return Railing guards ----
        v_cant = check_watertight("LND_CANT", sc.need("LND_CANT")[0]).volume
        tm_col = check_watertight("LND_COL", sc.need("LND_COL")[0])
        tm_wall = check_watertight("LND_WALL", sc.need("LND_WALL")[0])
        need(tm_wall.volume > tm_col.volume > v_cant,
             f"landing volume order wrong: cant={v_cant:.4f}, col={tm_col.volume:.4f}, wall={tm_wall.volume:.4f}")
        need(tm_col.bounds[0][2] <= 1e-4 and tm_wall.bounds[0][2] <= 1e-4, "landing supports did not reach stair base z=0")

        rl_tm = check_watertight("RL_ST", sc.need("RL_ST")[0])
        # Open far edge of LND_CANT is x = 3.44 -> return guard must sit near x = 3.40 at z in [1.5, 2.5].
        rl_far = rl_tm.vertices[(rl_tm.vertices[:, 0] > 3.2) & (rl_tm.vertices[:, 2] >= 1.5)]
        need(len(rl_far) > 0, f"RL_ST missing automatic return guard on open far edge of LND_CANT: max_x={rl_tm.bounds[1][0]}")

        # ---- 4. Solid-skirt Site terrain & clash exclusion ----
        site_tm = check_watertight("SITE", sc.need("SITE")[0])
        want_site_vol, want_zbot = expected_skirt_volume(tverts, ttris, 1.5)
        need(close(site_tm.volume, want_site_vol, 1e-4, 1e-4), f"SITE volume {site_tm.volume:.4f} != {want_site_vol:.4f}")
        need(close(site_tm.bounds[0][2], want_zbot, 1e-4, 1e-4), f"SITE bottom {site_tm.bounds[0][2]:.4f} != {want_zbot:.4f}")

        # Clash check: ZERO hard clashes (incl. hip roof corners, trusses vs gable walls, Site vs foundations/slab/underground pipe!)
        # and ZERO soft clashes against SITE even at clearance=0.10.
        r_cl = run_bim(bim, ["clash", p, "--clearance", "0.10", "--json"], expect_rc=0)
        cl = json.loads(r_cl.stdout)
        need(not cl["hard"], f"unexpected hard clashes: {cl['hard']}")
        site_soft = [c for c in cl["soft"] if c["a"] == "SITE" or c["b"] == "SITE"]
        need(not site_soft, f"Site should be excluded from soft clashes: {site_soft}")

        # Verify earth_depth = 0 disables skirt.
        p0 = os.path.join(tmp, "proj_flat")
        run_bim(bim, ["init", p0])
        flat_ops = os.path.join(tmp, "flat.json")
        with open(flat_ops, "w") as f:
            json.dump({"schema": 3, "ops": [
                {"op": "create", "id": "SITE0", "kind": "Site", "props": {
                    "earth_depth": 0.0, "terrain_vertices": tverts, "terrain_triangles": ttris,
                }},
            ]}, f)
        run_bim(bim, ["apply", p0, flat_ops])
        g0 = os.path.join(tmp, "flat.gltf")
        run_bim(bim, ["export", p0, "--format", "gltf", "--out", g0])
        sc0 = load_gltf(g0)
        need(not combined_trimesh(sc0.need("SITE0")[0]).is_watertight, "earth_depth=0 should produce an open terrain surface")

        # ---- 5. IFC4 export integrity ----
        run_bim(bim, ["export", p, "--format", "ifc", "--out", ifc_path])
        ifc = ifcopenshell.open(ifc_path)
        need(ifc.schema == "IFC4", f"expected IFC4, got {ifc.schema}")

        settings = ifcopenshell.geom.settings()
        settings.set("use-world-coords", True)

        def geom_tm(ent):
            g = ifcopenshell.geom.create_shape(settings, ent).geometry
            v = np.asarray(g.verts, float).reshape((-1, 3))
            f = np.asarray(g.faces, int).reshape((-1, 3))
            return trimesh.Trimesh(vertices=v, faces=f, process=True)

        # IfcSite solid skirt closed, matching volume, and dual grass/earth styles.
        ifc_site = ifc.by_type("IfcSite")[0]
        s_tm = geom_tm(ifc_site)
        need(s_tm.is_watertight and close(s_tm.volume, want_site_vol, 1e-4, 1e-3),
             f"IfcSite geometry invalid: watertight={s_tm.is_watertight}, vol={s_tm.volume:.4f} vs {want_site_vol:.4f}")
        site_styles = set()
        for it in ifc_site.Representation.Representations[0].Items:
            for face in it.Outer.CfsFaces:
                for st in getattr(face, "StyledByItem", []):
                    for s in st.Styles:
                        site_styles.add(s.id())
        need(len(site_styles) >= 2, f"IfcSite expected >= 2 distinct styles (grass top + soil skirt), got {len(site_styles)}")

        # IfcRoof aggregates IfcSlab.ROOF + IfcMember detailing parts (all watertight).
        roof_members = [m for m in ifc.by_type("IfcMember") if m.ObjectType in ("RidgeCap", "Downpipe", "RoofFraming")]
        need(len(roof_members) >= 4, f"expected >= 4 roof detailing IfcMember elements, got {[(m.Name, m.ObjectType) for m in roof_members]}")
        for m in roof_members:
            tm = geom_tm(m)
            need(tm.is_watertight and tm.volume > 1e-5, f"{m.Name} ({m.ObjectType}) invalid IFC geometry")

        # Glazed French door & detailed window carry multiple styled materials & are watertight.
        d_fr = next(d for d in ifc.by_type("IfcDoor") if d.Name == "D_FRENCH")
        w_sa = next(w for w in ifc.by_type("IfcWindow") if w.Name == "W_SASH")
        for ent in (d_fr, w_sa):
            tm = geom_tm(ent)
            need(tm.is_watertight, f"{ent.Name} IFC geometry not watertight")
            styles = set()
            for it in ent.Representation.Representations[0].Items:
                for face in it.Outer.CfsFaces:
                    for st in getattr(face, "StyledByItem", []):
                        for s in st.Styles:
                            styles.add(s.id())
            need(len(styles) >= 4, f"{ent.Name} expected >= 4 distinct IFC styles, got {len(styles)}")

        # Supported landings preserve openbim_StairLanding.support and exact volumes.
        l_wall = next(l for l in ifc.by_type("IfcSlab") if l.Name == "LND_WALL")
        l_tm = geom_tm(l_wall)
        need(l_tm.is_watertight and close(l_tm.volume, tm_wall.volume, 1e-4, 1e-3),
             f"LND_WALL IFC vol {l_tm.volume:.4f} != {tm_wall.volume:.4f}")

        print("T15.2 python checks: all passed")


if __name__ == "__main__":
    try:
        main()
    except Fail as e:
        print(f"T15.2 FAIL: {e}", file=sys.stderr)
        sys.exit(1)
