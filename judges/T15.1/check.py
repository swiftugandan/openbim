"""T15.1 oracle judge: priority wall-slab trimming, RoofOpening, Chimney, clashes & IFC4 round-trip."""
import json
import math
import os
import subprocess
import sys
import tempfile

import ifcopenshell
import ifcopenshell.geom
import ifcopenshell.util.shape as ush

REL = 1e-4
ABS = 1e-5


class Fail(Exception):
    pass


def need(cond, msg):
    if not cond:
        raise Fail(msg)


def close(a, b, rel=REL, absol=ABS):
    return abs(a - b) <= max(rel * max(abs(a), abs(b)), absol)


def run_bim(bim, args, expect_rc=0):
    r = subprocess.run([bim, *args], capture_output=True, text=True, timeout=60)
    if expect_rc is not None:
        need(r.returncode == expect_rc, f"bim {' '.join(args)} exited {r.returncode} (want {expect_rc}): {r.stderr[:400]}")
    return r


def ref(eid):
    return {"ref": eid}


def build_ops():
    return {
        "schema": 3,
        "ops": [
            # Levels with human-readable names.
            {"op": "create", "id": "L0", "kind": "Level", "props": {"elevation": 0.0, "name": "Ground Floor"}},
            {"op": "create", "id": "L1", "kind": "Level", "props": {"elevation": 3.0, "name": "First Floor"}},
            {"op": "create", "id": "L2", "kind": "Level", "props": {"elevation": 6.0, "name": "Roof Level"}},
            # Materials exercising join_priority ladder, fc, bearing_capacity, texture, texture_scale.
            {"op": "create", "id": "M_BRICK", "kind": "Material", "props": {
                "name": "Facing Brick", "density": 1800.0, "conductivity": 0.77,
                "join_priority": 750.0, "fc": 20e6, "texture": "brick", "texture_scale": 0.85,
                "base_color": "#a84a32", "hatch_pattern": "brick",
            }},
            {"op": "create", "id": "M_INSUL", "kind": "Material", "props": {
                "name": "PIR Insulation", "density": 35.0, "conductivity": 0.022,
                "join_priority": 700.0, "base_color": "#d8c060", "hatch_pattern": "insulation",
            }},
            # Deliberately omit join_priority on Concrete Block to verify default 500 (not 800).
            {"op": "create", "id": "M_BLOCK", "kind": "Material", "props": {
                "name": "Concrete Block", "density": 1400.0, "conductivity": 0.51,
                "fc": 7.5e6, "base_color": "#888a8c", "hatch_pattern": "concrete",
            }},
            {"op": "create", "id": "M_PLASTER", "kind": "Material", "props": {
                "name": "Gypsum Plaster", "density": 800.0, "conductivity": 0.25,
                "join_priority": 200.0, "texture": "plaster", "texture_scale": 1.5,
                "base_color": "#eceae4",
            }},
            {"op": "create", "id": "M_SLAB", "kind": "Material", "props": {
                "name": "Concrete Slab", "density": 2400.0, "conductivity": 1.6,
                "join_priority": 600.0, "fc": 30e6, "bearing_capacity": 150000.0,
                "texture": "concrete", "texture_scale": 2.0, "base_color": "#9a9c9e",
            }},
            {"op": "create", "id": "M_COPING", "kind": "Material", "props": {
                "name": "Limestone Coping", "density": 2200.0, "base_color": "#c8c0b0",
            }},
            # Cavity wall type with explicit layer_role (total t = 0.32 m: outer leaves 0.10+0.10, core 0.10, finish 0.02).
            {"op": "create", "id": "WT_CAV", "kind": "WallType", "props": {
                "layer_thickness": [0.10, 0.10, 0.10, 0.02],
                "layer_material": [ref("M_BRICK"), ref("M_INSUL"), ref("M_BLOCK"), ref("M_PLASTER")],
                "layer_role": ["cladding", "insulation", "core", "finish_int"],
            }},
            # Cavity wall type WITHOUT layer_role (tests pure join_priority fallback: 750 > 600 vs 500 <= 600).
            {"op": "create", "id": "WT_NOROLE", "kind": "WallType", "props": {
                "layer_thickness": [0.10, 0.15],
                "layer_material": [ref("M_BRICK"), ref("M_BLOCK")],
            }},
            # W_EXT runs (8,0)->(0,0) so left (+l = -y) is exterior brick/insul, right (-l = +y) is block/plaster.
            # Overlaps S1 vertically [2.8, 3.0].
            {"op": "create", "id": "W_EXT", "kind": "Wall", "props": {
                "level": ref("L0"), "x1": 8.0, "y1": 0.0, "x2": 0.0, "y2": 0.0, "height": 3.0, "type": ref("WT_CAV"),
            }},
            # Door with explicit tag and panel_style.
            {"op": "create", "id": "D_MAIN", "kind": "Opening", "props": {
                "host": ref("W_EXT"), "kind": "door", "tag": "D01", "panel_style": "half_glazed",
                "glazing_ratio": 0.45, "offset": 3.0, "sill": 0.0, "width": 1.0, "height": 2.1, "swing": "left_in",
            }},
            # Slab S1 at L1 (top 3.0, bottom 2.8) spanning y in [-0.16, 6.0] covering full W_EXT thickness.
            {"op": "create", "id": "S1", "kind": "Slab", "props": {
                "level": ref("L1"), "boundary": [0.0, -0.16, 8.0, -0.16, 8.0, 6.0, 0.0, 6.0],
                "thickness": 0.20, "material": ref("M_SLAB"),
            }},
            # SlabOpening allowing CH_ROOF (0.8 x 0.6 centred at 2.6, 1.6) to pass cleanly through S1.
            {"op": "create", "id": "SO_CH", "kind": "SlabOpening", "props": {
                "host": ref("S1"), "boundary": [2.2, 1.3, 3.0, 1.3, 3.0, 1.9, 2.2, 1.9],
            }},
            # Double-height cavity wall W_MID split cleanly mid-wall by S_MID [2.8, 3.0].
            {"op": "create", "id": "W_MID", "kind": "Wall", "props": {
                "level": ref("L0"), "x1": 18.0, "y1": 0.0, "x2": 12.0, "y2": 0.0, "height": 6.0, "type": ref("WT_CAV"),
            }},
            {"op": "create", "id": "S_MID", "kind": "Slab", "props": {
                "level": ref("L1"), "boundary": [12.0, -0.16, 18.0, -0.16, 18.0, 4.0, 12.0, 4.0],
                "thickness": 0.20, "material": ref("M_SLAB"),
            }},
            # Priority-only wall (no layer_role) overlapping S_NR.
            {"op": "create", "id": "W_NR", "kind": "Wall", "props": {
                "level": ref("L0"), "x1": 28.0, "y1": 0.0, "x2": 22.0, "y2": 0.0, "height": 3.0, "type": ref("WT_NOROLE"),
            }},
            {"op": "create", "id": "S_NR", "kind": "Slab", "props": {
                "level": ref("L1"), "boundary": [22.0, -0.125, 28.0, -0.125, 28.0, 4.0, 22.0, 4.0],
                "thickness": 0.20, "material": ref("M_SLAB"),
            }},
            # Gable roof with RoofOpening hosted on Roof (RO_PARENT) and on RoofPlane (RO_PLANE).
            {"op": "create", "id": "R1", "kind": "Roof", "props": {
                "level": ref("L2"), "fascia_depth": 0.20, "soffit_width": 0.0, "gutter": False,
            }},
            {"op": "create", "id": "RP_S", "kind": "RoofPlane", "props": {
                "roof": ref("R1"), "boundary": [0.0, 0.0, 8.0, 0.0, 8.0, 3.0, 0.0, 3.0],
                "slope": 0.5, "angle": math.pi / 2.0, "thickness": 0.25, "base": 0.0,
            }},
            {"op": "create", "id": "RP_N", "kind": "RoofPlane", "props": {
                "roof": ref("R1"), "boundary": [0.0, 3.0, 8.0, 3.0, 8.0, 6.0, 0.0, 6.0],
                "slope": 0.5, "angle": -math.pi / 2.0, "thickness": 0.25, "base": 1.5,
            }},
            # RO_PARENT cuts RP_S (area 1.2 * 1.2 = 1.44 m^2).
            {"op": "create", "id": "RO_PARENT", "kind": "RoofOpening", "props": {
                "host": ref("R1"), "boundary": [2.0, 1.0, 3.2, 1.0, 3.2, 2.2, 2.0, 2.2],
            }},
            # RO_PLANE cuts RP_N (area 1.0 * 1.0 = 1.0 m^2).
            {"op": "create", "id": "RO_PLANE", "kind": "RoofOpening", "props": {
                "host": ref("RP_N"), "boundary": [4.5, 4.0, 5.5, 4.0, 5.5, 5.0, 4.5, 5.0],
            }},
            # Chimney flush against W_EXT exterior face (y = -0.16), so chimney y in [-0.76, -0.16].
            {"op": "create", "id": "CH_FLUSH", "kind": "Chimney", "props": {
                "level": ref("L0"), "top": ref("L2"), "x": 1.2, "y": -0.46, "width": 0.8, "depth": 0.6,
                "coping_overhang": 0.06, "flue_count": 2, "flashing": True,
                "material": ref("M_BRICK"), "coping_material": ref("M_COPING"),
            }},
            # Chimney passing through RP_S / RO_PARENT with lead flashing collar.
            {"op": "create", "id": "CH_ROOF", "kind": "Chimney", "props": {
                "level": ref("L0"), "height": 8.5, "x": 2.6, "y": 1.6, "width": 0.8, "depth": 0.6,
                "coping_overhang": 0.05, "flue_count": 2, "flashing": True,
                "material": ref("M_BRICK"), "coping_material": ref("M_COPING"),
            }},
            # SectionMarker annotation.
            {"op": "create", "id": "SM_A", "kind": "SectionMarker", "props": {
                "label": "A", "x1": -1.0, "y1": 3.0, "x2": 9.0, "y2": 3.0,
                "direction": "left", "sheet_ref": "A201", "view": "section:-1,3,9,3",
            }},
            # Electrical MepSystem (no density / viscosity).
            {"op": "create", "id": "SYS_ELEC", "kind": "MepSystem", "props": {
                "name": "Mains Power", "service": "electrical", "medium": "electricity",
            }},
            {"op": "create", "id": "P_SRC", "kind": "Port", "props": {
                "system": ref("SYS_ELEC"), "x": 1.2, "y": -2.0, "z": 1.5, "kind": "source",
            }},
            {"op": "create", "id": "P_SINK", "kind": "Port", "props": {
                "system": ref("SYS_ELEC"), "x": 1.2, "y": 0.5, "z": 1.5, "kind": "sink",
            }},
        ],
    }


def check_manifold_trimesh(el_name, geom_obj):
    import numpy as np
    import trimesh
    verts = np.asarray(geom_obj.verts, dtype=float).reshape((-1, 3))
    faces = np.asarray(geom_obj.faces, dtype=int).reshape((-1, 3))
    tm = trimesh.Trimesh(vertices=verts, faces=faces, process=True)
    need(tm.is_watertight, f"{el_name}: mesh is not watertight/closed 2-manifold")
    return tm


def main():
    bim = sys.argv[1]
    with tempfile.TemporaryDirectory() as tmp:
        p1 = os.path.join(tmp, "p1")
        p2 = os.path.join(tmp, "p2")
        ops_path = os.path.join(tmp, "ops.json")
        ifc_path = os.path.join(tmp, "model.ifc")
        with open(ops_path, "w") as f:
            json.dump(build_ops(), f, indent=1)

        run_bim(bim, ["init", p1])
        run_bim(bim, ["apply", p1, ops_path])

        # 1. Arch solve closed-form volumes.
        solve = json.loads(run_bim(bim, ["solve", p1, "--trade", "arch", "--json"]).stdout)
        walls = {w["id"]: w for w in solve["walls"]}
        slabs = {s["id"]: s for s in solve["slabs"]}
        roofs = {r["id"]: r for r in solve["roofs"]}

        # W_EXT: 8m x 3m minus D_MAIN (1.0 x 2.1); brick/insul continuous (3.0m), block/plaster trimmed to 2.8m.
        d_area = 1.0 * 2.1
        want_ext_layers = [
            0.10 * (8.0 * 3.0 - d_area),  # brick
            0.10 * (8.0 * 3.0 - d_area),  # insul
            0.10 * (8.0 * 2.8 - d_area),  # block
            0.02 * (8.0 * 2.8 - d_area),  # plaster
        ]
        got_ext_layers = [l["volume"] for l in walls["W_EXT"]["layers"]]
        for i, (g, w) in enumerate(zip(got_ext_layers, want_ext_layers)):
            need(close(g, w), f"W_EXT layer {i}: volume {g:.6f} != {w:.6f}")
        need(close(walls["W_EXT"]["volume"], sum(want_ext_layers)),
             f"W_EXT total volume {walls['W_EXT']['volume']:.6f} != {sum(want_ext_layers):.6f}")

        # S1: raw 8 x 6.16 = 49.28 minus outer leaves (0.20 x 8 = 1.60) minus SO_CH (0.8 x 0.6 = 0.48) = 47.20 m^2.
        need(close(slabs["S1"]["area"], 47.20), f"S1 area {slabs['S1']['area']:.6f} != 47.20")
        need(close(slabs["S1"]["volume"], 47.20 * 0.20), f"S1 volume {slabs['S1']['volume']:.6f} != {47.20 * 0.20:.6f}")

        # W_MID: 6m x 6m split cleanly mid-wall by S_MID [2.8, 3.0] -> outer 6.0m, inner 5.8m.
        want_mid_layers = [0.10 * 6.0 * 6.0, 0.10 * 6.0 * 6.0, 0.10 * 6.0 * 5.8, 0.02 * 6.0 * 5.8]
        for i, (g, w) in enumerate(zip([l["volume"] for l in walls["W_MID"]["layers"]], want_mid_layers)):
            need(close(g, w), f"W_MID layer {i}: volume {g:.6f} != {w:.6f}")
        need(close(slabs["S_MID"]["area"], 6.0 * (4.16 - 0.20)), f"S_MID area {slabs['S_MID']['area']:.6f}")

        # W_NR (no layer_role, pure join_priority: brick 750 > 600, concrete block default 500 <= 600).
        want_nr_layers = [0.10 * 6.0 * 3.0, 0.15 * 6.0 * 2.8]
        for i, (g, w) in enumerate(zip([l["volume"] for l in walls["W_NR"]["layers"]], want_nr_layers)):
            need(close(g, w), f"W_NR layer {i}: volume {g:.6f} != {w:.6f}")
        need(close(slabs["S_NR"]["area"], 6.0 * (4.125 - 0.10)), f"S_NR area {slabs['S_NR']['area']:.6f}")

        # Roof R1: raw plan area = 8*3 + 8*3 = 48 m^2 minus RO_PARENT (1.44) minus RO_PLANE (1.0) = 45.56 m^2.
        want_roof_plan = 48.0 - 1.44 - 1.0
        want_roof_vol = want_roof_plan * 0.25
        want_roof_area = want_roof_plan * math.sqrt(1.0 + 0.5 * 0.5)
        need(close(roofs["R1"]["volume"], want_roof_vol), f"R1 volume {roofs['R1']['volume']:.6f} != {want_roof_vol:.6f}")
        need(close(roofs["R1"]["area"], want_roof_area), f"R1 area {roofs['R1']['area']:.6f} != {want_roof_area:.6f}")

        # 2. Clash checks: ZERO wall-slab clashes, ZERO flush (CH_FLUSH, W_EXT) clash (even with clearance 0.05).
        clash = json.loads(run_bim(bim, ["clash", p1, "--clearance", "0.05", "--json"]).stdout)
        ws_pairs = {("W_EXT", "S1"), ("W_MID", "S_MID"), ("W_NR", "S_NR"), ("CH_FLUSH", "W_EXT")}
        for c in clash["hard"]:
            pair = (c["a"], c["b"])
            rpair = (c["b"], c["a"])
            need(pair not in ws_pairs and rpair not in ws_pairs, f"unexpected hard clash {c}")
        for c in clash["soft"]:
            pair = (c["a"], c["b"])
            rpair = (c["b"], c["a"])
            need(pair != ("CH_FLUSH", "W_EXT") and rpair != ("CH_FLUSH", "W_EXT"),
                 f"flush chimney-wall should not soft-clash: {c}")

        # Add a pipe hitting CH_FLUSH and verify clash catches it; add a non-flush chimney piercing W_EXT.
        p_clash = os.path.join(tmp, "p_clash")
        run_bim(bim, ["init", p_clash])
        run_bim(bim, ["apply", p_clash, ops_path])
        hit_ops = os.path.join(tmp, "hit.json")
        with open(hit_ops, "w") as f:
            json.dump({"schema": 3, "ops": [
                {"op": "create", "id": "PIPE_HIT", "kind": "Segment", "props": {
                    "from": ref("P_SRC"), "to": ref("P_SINK"), "shape": "round", "diameter": 0.10, "roughness": 1e-4,
                }},
                {"op": "create", "id": "CH_BAD", "kind": "Chimney", "props": {
                    "level": ref("L0"), "height": 3.0, "x": 6.0, "y": 0.0, "width": 0.8, "depth": 0.6,
                }},
            ]}, f)
        run_bim(bim, ["apply", p_clash, hit_ops])
        r_cl = run_bim(bim, ["clash", p_clash, "--json"], expect_rc=1)
        ch_hard = {(c["a"], c["b"]) for c in json.loads(r_cl.stdout)["hard"]}
        need(("CH_FLUSH", "PIPE_HIT") in ch_hard or ("PIPE_HIT", "CH_FLUSH") in ch_hard,
             f"pipe hitting chimney was not caught: {ch_hard}")
        need(("CH_BAD", "W_EXT") in ch_hard or ("W_EXT", "CH_BAD") in ch_hard,
             f"non-flush chimney piercing wall was not caught: {ch_hard}")

        # 3. Export IFC4 and verify structure, geometry, manifoldness & distinct materials via ifcopenshell.
        run_bim(bim, ["export", p1, "--format", "ifc", "--out", ifc_path])
        ifc = ifcopenshell.open(ifc_path)
        need(ifc.schema == "IFC4", f"expected IFC4, got {ifc.schema}")

        storey_names = {s.Name for s in ifc.by_type("IfcBuildingStorey")}
        need(storey_names == {"Ground Floor", "First Floor", "Roof Level"}, f"storey names mismatch: {storey_names}")

        need(len(ifc.by_type("IfcChimney")) == 2, f"expected 2 IfcChimney, got {len(ifc.by_type('IfcChimney'))}")
        need(len(ifc.by_type("IfcAnnotation")) == 1, f"expected 1 IfcAnnotation, got {len(ifc.by_type('IfcAnnotation'))}")

        doors = ifc.by_type("IfcDoor")
        need(len(doors) == 1 and doors[0].Tag == "D01", f"expected IfcDoor Tag=D01, got {[(d.Name, d.Tag) for d in doors]}")

        # Verify IfcOpeningElement voids IfcSlab.ROOF.
        roof_voids = [
            rel for rel in ifc.by_type("IfcRelVoidsElement")
            if rel.RelatingBuildingElement.is_a("IfcSlab") and rel.RelatingBuildingElement.PredefinedType == "ROOF"
        ]
        need(len(roof_voids) == 2, f"expected 2 IfcRelVoidsElement on IfcSlab.ROOF, got {len(roof_voids)}")

        # Verify electrical IfcDistributionSystem.
        elec_sys = [s for s in ifc.by_type("IfcDistributionSystem") if s.PredefinedType == "ELECTRICAL"]
        need(len(elec_sys) == 1, f"expected 1 ELECTRICAL IfcDistributionSystem, got {elec_sys}")

        # Verify geometry in ifcopenshell.geom: watertight, W_EXT brick z_max == 3.0 & inner stopped at 2.8, chimney > shaft.
        settings = ifcopenshell.geom.settings()
        settings.set("use-world-coords", True)

        def geom_of(ent):
            return ifcopenshell.geom.create_shape(settings, ent).geometry

        w_ext_ifc = next(w for w in ifc.by_type("IfcWall") if w.Name == "W_EXT")
        s1_ifc = next(s for s in ifc.by_type("IfcSlab") if s.Name == "S1")
        w_tm = check_manifold_trimesh("W_EXT", geom_of(w_ext_ifc))
        s_tm = check_manifold_trimesh("S1", geom_of(s1_ifc))
        need(close(ush.get_volume(geom_of(w_ext_ifc)), walls["W_EXT"]["volume"]),
             f"W_EXT IFC volume {ush.get_volume(geom_of(w_ext_ifc))} != {walls['W_EXT']['volume']}")
        need(close(ush.get_volume(geom_of(s1_ifc)), slabs["S1"]["volume"]),
             f"S1 IFC volume {ush.get_volume(geom_of(s1_ifc))} != {slabs['S1']['volume']}")
        # Verify unbroken outer leaf reaches z = 3.0 on exterior side (y < 0.04) and stopped at z = 2.8 on interior side (y > 0.05).
        upper_verts = w_tm.vertices[w_tm.vertices[:, 2] > 2.85]
        need(len(upper_verts) > 0 and upper_verts[:, 2].max() >= 3.0 - 1e-4, "W_EXT outer leaf did not reach z=3.0")
        need(upper_verts[:, 1].max() <= 0.04 + 1e-4, f"W_EXT core/finish leaked above z=2.8: max y={upper_verts[:, 1].max()}")

        # Verify CH_ROOF has coping + flue pots + flashing collar (height > 8.5 + 0.10 and distinct styled colors >= 4).
        ch_roof_ifc = next(c for c in ifc.by_type("IfcChimney") if c.Name == "CH_ROOF")
        ch_geo = geom_of(ch_roof_ifc)
        ch_tm = check_manifold_trimesh("CH_ROOF", ch_geo)
        need(ch_tm.bounds[1][2] >= 8.5 + 0.10 + 0.30 - 1e-4, f"CH_ROOF missing coping/flue height: {ch_tm.bounds}")
        # Shaft vol = 0.8*0.6*8.5 = 4.08, coping = 0.9*0.7*0.10 = 0.063, plus flue pots + flashing > 4.15.
        need(ch_tm.volume > 4.15, f"CH_ROOF volume too small (missing pots/flashing?): {ch_tm.volume}")
        # Distinct IfcSurfaceStyleShading colours attached via IfcStyledItem on CH_ROOF faces.
        ch_styles = set()
        for item in ch_roof_ifc.Representation.Representations[0].Items:
            for face in item.Outer.CfsFaces:
                for styled in getattr(face, "StyledByItem", []):
                    for st in styled.Styles:
                        ch_styles.add(st.id())
        need(len(ch_styles) >= 4, f"expected >= 4 distinct materials on CH_ROOF (shaft, coping, flues, flashing), got {len(ch_styles)}")

        # 4. Symmetric IFC4 re-import into fresh project P2 and verify round-trip fidelity within 1e-4.
        run_bim(bim, ["init", p2])
        run_bim(bim, ["import", p2, ifc_path])
        solve2 = json.loads(run_bim(bim, ["solve", p2, "--trade", "arch", "--json"]).stdout)
        walls2 = {w["id"]: w for w in solve2["walls"]}
        slabs2 = {s["id"]: s for s in solve2["slabs"]}
        roofs2 = {r["id"]: r for r in solve2["roofs"]}

        # Inspect restored properties via bim show by matching exported GlobalId -> ULID.
        def ulid_of_guid(g):
            crock = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
            n = int(ifcopenshell.guid.expand(g), 16)
            return "".join(crock[(n >> (5 * (25 - i))) & 31] for i in range(26))

        def show(pdir, eid):
            return json.loads(run_bim(bim, ["show", pdir, eid, "--json"]).stdout)

        # Levels.
        for s in ifc.by_type("IfcBuildingStorey"):
            d = show(p2, ulid_of_guid(s.GlobalId))
            need(d["kind"] == "Level" and d["props"].get("name") == s.Name, f"Level name mismatch: {d}")

        # Opening tag & panel_style.
        op_ifc = next(o for o in ifc.by_type("IfcOpeningElement") if o.Name == "D_MAIN")
        d_op = show(p2, ulid_of_guid(op_ifc.GlobalId))
        need(d_op["kind"] == "Opening" and d_op["props"].get("tag") == "D01" and d_op["props"].get("panel_style") == "half_glazed",
             f"Opening tag/panel_style mismatch: {d_op}")

        # RoofOpenings.
        ro_ifcs = [o for o in ifc.by_type("IfcOpeningElement") if o.ObjectType == "RoofOpening"]
        need(len(ro_ifcs) == 2, f"expected 2 RoofOpening IfcOpeningElements, got {len(ro_ifcs)}")
        for ro in ro_ifcs:
            d_ro = show(p2, ulid_of_guid(ro.GlobalId))
            need(d_ro["kind"] == "RoofOpening", f"RoofOpening round-trip kind mismatch: {d_ro}")

        # Chimneys.
        ch_d = show(p2, ulid_of_guid(ch_roof_ifc.GlobalId))
        need(ch_d["kind"] == "Chimney" and close(ch_d["props"]["height"], 8.5) and ch_d["props"].get("flue_count") == 2,
             f"Chimney round-trip mismatch: {ch_d}")

        # SectionMarker.
        sm_ifc = ifc.by_type("IfcAnnotation")[0]
        sm_d = show(p2, ulid_of_guid(sm_ifc.GlobalId))
        need(sm_d["kind"] == "SectionMarker" and sm_d["props"].get("label") == "A" and sm_d["props"].get("sheet_ref") == "A201",
             f"SectionMarker round-trip mismatch: {sm_d}")

        # Electrical MepSystem (no injected density/viscosity).
        el_d = show(p2, ulid_of_guid(elec_sys[0].GlobalId))
        need(el_d["kind"] == "MepSystem" and el_d["props"].get("service") == "electrical" and el_d["props"].get("medium") == "electricity",
             f"electrical MepSystem mismatch: {el_d}")
        need("density" not in el_d["props"] and "viscosity" not in el_d["props"],
             f"electrical MepSystem should omit density/viscosity: {el_d}")

        # Material psets.
        brick_ps = next(ps for ps in ifc.by_type("IfcPropertySet") if ps.Name == "openbim_Material"
                        and any(p.Name == "name" and p.NominalValue.wrappedValue == "Facing Brick" for p in ps.HasProperties))
        brick_guid = next(p.NominalValue.wrappedValue for p in brick_ps.HasProperties if p.Name == "guid")
        mb_d = show(p2, ulid_of_guid(brick_guid))
        need(mb_d["kind"] == "Material" and close(mb_d["props"]["join_priority"], 750.0)
             and mb_d["props"].get("texture") == "brick" and close(mb_d["props"]["texture_scale"], 0.85)
             and close(mb_d["props"]["fc"], 20e6), f"Material Brick pset mismatch: {mb_d}")

        slab_ps = next(ps for ps in ifc.by_type("IfcPropertySet") if ps.Name == "openbim_Material"
                       and any(p.Name == "name" and p.NominalValue.wrappedValue == "Concrete Slab" for p in ps.HasProperties))
        slab_guid = next(p.NominalValue.wrappedValue for p in slab_ps.HasProperties if p.Name == "guid")
        ms_d = show(p2, ulid_of_guid(slab_guid))
        need(close(ms_d["props"]["bearing_capacity"], 150000.0), f"Material bearing_capacity mismatch: {ms_d}")

        # Round-trip arch solve volume conservation within 1e-4.
        w_ext_id = ulid_of_guid(w_ext_ifc.GlobalId)
        s1_id = ulid_of_guid(s1_ifc.GlobalId)
        need(close(walls2[w_ext_id]["volume"], walls["W_EXT"]["volume"]),
             f"round-trip W_EXT vol {walls2[w_ext_id]['volume']} != {walls['W_EXT']['volume']}")
        need(close(slabs2[s1_id]["volume"], slabs["S1"]["volume"]),
             f"round-trip S1 vol {slabs2[s1_id]['volume']} != {slabs['S1']['volume']}")
        r1_ifc = next(r for r in ifc.by_type("IfcRoof") if r.Name == "R1")
        r1_id = ulid_of_guid(r1_ifc.GlobalId)
        need(close(roofs2[r1_id]["volume"], roofs["R1"]["volume"]),
             f"round-trip R1 vol {roofs2[r1_id]['volume']} != {roofs['R1']['volume']}")

        print("T15.1 python checks: all passed")


if __name__ == "__main__":
    try:
        main()
    except Fail as e:
        print(f"T15.1 FAIL: {e}", file=sys.stderr)
        sys.exit(1)
