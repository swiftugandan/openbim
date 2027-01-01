#!/usr/bin/env python3
"""Reproducible generator for Oakridge House (OpenBIM v2 reference model).

Usage:
  python3 examples/oakridge-house/build.py
"""
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent


def find_bim() -> str:
    env_bim = os.environ.get("BIM_BIN")
    if env_bim and Path(env_bim).is_file():
        return env_bim
    for rel in (
        ".build/judges/debug/bim",
        ".build/judges/release/bim",
        "target/debug/bim",
        "target/release/bim",
    ):
        cand = REPO / rel
        if cand.is_file():
            return str(cand)
    which = shutil.which("bim")
    if which:
        return which
    raise FileNotFoundError("Could not locate `bim` binary (build bim-cli first)")


def ref(eid: str) -> dict:
    return {"ref": eid}


def create(eid: str, kind: str, props: dict) -> dict:
    return {"op": "create", "id": eid, "kind": kind, "props": props}


def run_bim(bim: str, args: list[str]) -> str:
    proc = subprocess.run([bim, *args], capture_output=True, text=True)
    if proc.returncode != 0:
        raise RuntimeError(
            f"bim {' '.join(args)} failed (exit {proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return proc.stdout


def build_ops() -> list[dict]:
    ops: list[dict] = []

    # ------------------------------------------------------------------ Materials
    ops += [
        create("MAT_GRASS", "Material", {
            "name": "Meadow grass", "base_color": "#617d47", "roughness": 0.94, "hatch_pattern": "solid",
        }),
        create("MAT_BRICK", "Material", {
            "name": "Facing brickwork", "density": 1900.0, "conductivity": 0.77,
            "base_color": "#9e4d37", "roughness": 0.85, "hatch_pattern": "brick", "cut_color": "#7c3726",
        }),
        create("MAT_INSUL", "Material", {
            "name": "Mineral wool cavity insulation", "density": 45.0, "conductivity": 0.035,
            "base_color": "#e8c85a", "roughness": 0.92, "hatch_pattern": "insulation", "cut_color": "#b8962e",
        }),
        create("MAT_BLOCK", "Material", {
            "name": "Aerated concrete blockwork", "density": 1400.0, "conductivity": 0.51,
            "base_color": "#a8a6a1", "roughness": 0.88, "hatch_pattern": "concrete", "cut_color": "#666666",
        }),
        create("MAT_PLASTER", "Material", {
            "name": "Gypsum skim plaster", "density": 1000.0, "conductivity": 0.40,
            "base_color": "#f5f2eb", "roughness": 0.90, "hatch_pattern": "solid", "cut_color": "#cccccc",
        }),
        create("MAT_GYPSUM", "Material", {
            "name": "Gypsum plasterboard", "density": 800.0, "conductivity": 0.25,
            "base_color": "#f5f2eb", "roughness": 0.90, "hatch_pattern": "solid",
        }),
        create("MAT_STUD_INSUL", "Material", {
            "name": "Insulated timber stud core", "density": 40.0, "conductivity": 0.022,
            "base_color": "#d4b88c", "roughness": 0.90, "hatch_pattern": "insulation",
        }),
        create("MAT_CONCRETE", "Material", {
            "name": "C30/37 structural concrete", "density": 2400.0, "conductivity": 1.65,
            "E": 30e9, "G": 12.5e9, "fy": 30e6,
            "base_color": "#8c9196", "roughness": 0.85, "hatch_pattern": "concrete",
        }),
        create("MAT_SLAB_OAK", "Material", {
            "name": "Timber floor deck", "density": 700.0, "conductivity": 0.15,
            "base_color": "#b58b60", "roughness": 0.48, "hatch_pattern": "wood",
        }),
        create("MAT_ROOF_INSUL", "Material", {
            "name": "Insulated pitched roof build-up", "density": 120.0, "conductivity": 0.036,
            "base_color": "#3b424c", "roughness": 0.62, "hatch_pattern": "ansi31",
        }),
        create("MAT_GLASS", "Material", {
            "name": "Triple low-E glazing", "density": 2500.0, "conductivity": 1.0,
            "base_color": "#b8d8e8", "roughness": 0.08, "metallic": 0.05,
            "transmission": 0.78, "hatch_pattern": "glass",
        }),
        create("MAT_FRAME", "Material", {
            "name": "Anthracite powder-coated aluminium", "density": 2700.0, "conductivity": 160.0,
            "base_color": "#334155", "roughness": 0.38, "metallic": 0.35, "hatch_pattern": "solid",
        }),
        create("MAT_TIMBER", "Material", {
            "name": "C24 structural oak / softwood", "density": 650.0, "conductivity": 0.14,
            "E": 12e9, "G": 7.5e8, "fy": 24e6,
            "base_color": "#8f623d", "roughness": 0.55, "hatch_pattern": "wood",
        }),
        create("MAT_STEEL", "Material", {
            "name": "S275 structural steel", "density": 7850.0, "conductivity": 50.0,
            "E": 210e9, "G": 81e9, "fy": 275e6,
            "base_color": "#475569", "roughness": 0.32, "metallic": 0.85, "hatch_pattern": "steel",
        }),
        create("MAT_CHIMNEY", "Material", {
            "name": "Chimney stack brickwork", "density": 1900.0, "conductivity": 0.77,
            "E": 12e9, "G": 5e9, "fy": 10e6,
            "base_color": "#8b402e", "roughness": 0.86, "hatch_pattern": "brick",
        }),
        create("MAT_COPPER", "Material", {
            "name": "Copper water pipe", "density": 8960.0, "conductivity": 380.0,
            "base_color": "#b87333", "roughness": 0.35, "metallic": 0.85,
        }),
        create("MAT_PVC", "Material", {
            "name": "uPVC soil & waste pipe", "density": 1400.0, "conductivity": 0.19,
            "base_color": "#475569", "roughness": 0.45,
        }),
        create("MAT_DUCT", "Material", {
            "name": "Galvanised steel duct", "density": 7850.0, "conductivity": 50.0,
            "base_color": "#94a3b8", "roughness": 0.35, "metallic": 0.75,
        }),
    ]

    # ------------------------------------------------------------------ Site
    # Gentle terrain mesh at z = -0.35..-0.30 (below ground slab bottom at -0.30)
    ops.append(create("SITE_OAKRIDGE", "Site", {
        "name": "Oakridge House Plot",
        "ground_elevation": -0.30,
        "true_north_angle": 0.2618,
        "display_units": "mm",
        "terrain_vertices": [
            -8.0, -8.0, -0.35,
            19.0, -8.0, -0.35,
            19.0, 18.0, -0.32,
            -8.0, 18.0, -0.32,
        ],
        "terrain_triangles": [0, 1, 2, 0, 2, 3],
        "material": ref("MAT_GRASS"),
    }))

    # ------------------------------------------------------------------ Levels
    ops += [
        create("L0_GROUND", "Level", {"elevation": 0.0}),
        create("L1_FIRST", "Level", {"elevation": 3.0}),
        create("L2_ROOF", "Level", {"elevation": 5.9}),
        create("L3_RIDGE", "Level", {"elevation": 9.2}),
    ]

    # ------------------------------------------------------------------ Grids
    ops += [
        create("GRID_A", "Grid", {"label": "A", "x1": 0.0,  "y1": -2.2, "x2": 0.0,  "y2": 11.8}),
        create("GRID_B", "Grid", {"label": "B", "x1": 4.2,  "y1": -2.2, "x2": 4.2,  "y2": 11.8}),
        create("GRID_C", "Grid", {"label": "C", "x1": 6.4,  "y1": -2.2, "x2": 6.4,  "y2": 11.8}),
        create("GRID_D", "Grid", {"label": "D", "x1": 11.0, "y1": -2.2, "x2": 11.0, "y2": 11.8}),
        create("GRID_1", "Grid", {"label": "1", "x1": -1.8, "y1": 0.0,  "x2": 12.5, "y2": 0.0}),
        create("GRID_2", "Grid", {"label": "2", "x1": -1.8, "y1": 2.6,  "x2": 12.5, "y2": 2.6}),
        create("GRID_3", "Grid", {"label": "3", "x1": -1.8, "y1": 5.8,  "x2": 12.5, "y2": 5.8}),
        create("GRID_4", "Grid", {"label": "4", "x1": -1.8, "y1": 8.6,  "x2": 12.5, "y2": 8.6}),
    ]

    # ------------------------------------------------------------------ WallTypes
    # WT_EXT: 0.355 m cavity wall -> U = 0.22 W/m²K (<= 0.26 UK-L & 0.35 EC)
    # WT_INT: 0.120 m insulated partition -> U = 0.23 W/m²K
    ops += [
        create("WT_EXT", "WallType", {
            "layer_thickness": [0.015, 0.10, 0.14, 0.10],
            "layer_material": [
                ref("MAT_PLASTER"), ref("MAT_BLOCK"), ref("MAT_INSUL"), ref("MAT_BRICK"),
            ],
        }),
        create("WT_INT", "WallType", {
            "layer_thickness": [0.015, 0.09, 0.015],
            "layer_material": [
                ref("MAT_GYPSUM"), ref("MAT_STUD_INSUL"), ref("MAT_GYPSUM"),
            ],
        }),
    ]

    # ------------------------------------------------------------------ Roof & RoofPlanes
    ops += [
        create("ROOF_MAIN", "Roof", {
            "level": ref("L2_ROOF"),
            "covering": ref("oakridge:roof-slate"),
            "material": ref("MAT_ROOF_INSUL"),
            "fascia_depth": 0.20,
            "soffit_width": 0.30,
            "gutter": True,
        }),
        create("RP_SOUTH", "RoofPlane", {
            "roof": ref("ROOF_MAIN"),
            "boundary": [-0.50, -0.50, 11.50, -0.50, 11.50, 4.30, -0.50, 4.30],
            "slope": 0.60,
            "angle": math.pi / 2.0,
            "thickness": 0.30,
            "base": 0.05,
        }),
        create("RP_NORTH", "RoofPlane", {
            "roof": ref("ROOF_MAIN"),
            "boundary": [-0.50, 4.30, 11.50, 4.30, 11.50, 9.10, -0.50, 9.10],
            "slope": 0.60,
            "angle": -math.pi / 2.0,
            "thickness": 0.30,
            "base": 2.93,
        }),
    ]

    # ------------------------------------------------------------------ Slabs & Stairwell Void
    ops += [
        create("SLAB_GROUND", "Slab", {
            "level": ref("L0_GROUND"),
            "boundary": [-0.18, -0.18, 11.18, -0.18, 11.18, 8.78, -0.18, 8.78],
            "thickness": 0.30,
            "material": ref("MAT_CONCRETE"),
            "finish_top": ref("oakridge:fin-oak"),
        }),
        create("SLAB_PORCH", "Slab", {
            "level": ref("L0_GROUND"),
            "boundary": [3.80, -1.55, 6.60, -1.55, 6.60, -0.18, 3.80, -0.18],
            "thickness": 0.20,
            "material": ref("MAT_CONCRETE"),
        }),
        create("SLAB_PATIO", "Slab", {
            "level": ref("L0_GROUND"),
            "boundary": [0.0, 8.78, 11.0, 8.78, 11.0, 11.20, 0.0, 11.20],
            "thickness": 0.18,
            "material": ref("MAT_CONCRETE"),
        }),
        create("SLAB_FIRST", "Slab", {
            "level": ref("L1_FIRST"),
            "boundary": [-0.18, -0.18, 11.18, -0.18, 11.18, 8.78, -0.18, 8.78],
            "thickness": 0.25,
            "material": ref("MAT_SLAB_OAK"),
            "finish_top": ref("oakridge:fin-oak"),
            "finish_bottom": ref("oakridge:fin-ceiling"),
        }),
        create("SLAB_OPEN_STAIR", "SlabOpening", {
            "host": ref("SLAB_FIRST"),
            "boundary": [4.30, 1.40, 5.45, 1.40, 5.45, 7.60, 4.30, 7.60],
        }),
        create("SLAB_CEILING", "Slab", {
            "level": ref("L2_ROOF"),
            "boundary": [0.18, 0.18, 10.82, 0.18, 10.82, 8.42, 0.18, 8.42],
            "thickness": 0.20,
            "material": ref("MAT_GYPSUM"),
            "finish_bottom": ref("oakridge:fin-ceiling"),
        }),
    ]

    def wall(wid, level, x1, y1, x2, y2, height, wtype, top_attach=None):
        props = {
            "level": ref(level),
            "x1": x1, "y1": y1, "x2": x2, "y2": y2,
            "height": height,
            "type": ref(wtype),
            "finish_left": ref("oakridge:fin-plaster"),
        }
        if wtype != "WT_EXT":
            props["finish_right"] = ref("oakridge:fin-plaster")
        if top_attach:
            props["top_attach"] = [ref(r) for r in top_attach]
        return create(wid, "Wall", props)

    exterior_walls = {
        "W_G_SOUTH", "W_G_EAST", "W_G_NORTH", "W_G_WEST",
        "W_1_SOUTH", "W_1_EAST", "W_1_NORTH", "W_1_WEST",
    }

    def opening(oid, host, kind, offset, sill, width, height, product, **extra):
        is_ext = host in exterior_walls
        props = {
            "host": ref(host),
            "kind": kind,
            "offset": offset,
            "sill": sill,
            "width": width,
            "height": height,
            "product": ref(product),
            "frame_depth": 0.355 if is_ext else 0.12,
            "frame_material": ref("MAT_FRAME"),
            "glass_material": ref("MAT_GLASS"),
            "leaf_material": ref("MAT_TIMBER"),
        }
        if is_ext and kind == "window":
            props["sill_projection"] = 0.06
        props.update(extra)
        return create(oid, "Opening", props)

    # ------------------------------------------------------------------ Ground Floor Walls
    ops += [
        wall("W_G_SOUTH", "L0_GROUND", 0.0, 0.0, 11.0, 0.0, 2.75, "WT_EXT"),
        wall("W_G_EAST",  "L0_GROUND", 11.0, 0.0, 11.0, 8.6, 2.75, "WT_EXT"),
        wall("W_G_NORTH", "L0_GROUND", 11.0, 8.6, 0.0, 8.6, 2.75, "WT_EXT"),
        wall("W_G_WEST",  "L0_GROUND", 0.0, 8.6, 0.0, 0.0, 2.75, "WT_EXT"),
        wall("W_G_HALL_W",  "L0_GROUND", 4.2, 0.0, 4.2, 8.6, 2.75, "WT_INT"),
        wall("W_G_HALL_E",  "L0_GROUND", 6.4, 0.0, 6.4, 8.6, 2.75, "WT_INT"),
        wall("W_G_KITCH_S", "L0_GROUND", 6.4, 2.6, 11.0, 2.6, 2.75, "WT_INT"),
        wall("W_G_WC_E",    "L0_GROUND", 8.4, 0.0, 8.4, 2.6, 2.75, "WT_INT"),
    ]

    # Strip foundations under exterior walls
    for fid, host in (
        ("FND_SOUTH", "W_G_SOUTH"),
        ("FND_EAST",  "W_G_EAST"),
        ("FND_NORTH", "W_G_NORTH"),
        ("FND_WEST",  "W_G_WEST"),
    ):
        ops.append(create(fid, "Foundation", {
            "kind": "strip", "host": ref(host),
            "width": 0.60, "depth": 0.30, "thickness": 0.30,
            "material": ref("MAT_CONCRETE"),
        }))

    # Ground Spaces
    ops += [
        create("SP_LIVING",         "Space", {"level": ref("L0_GROUND"), "x": 2.1, "y": 4.3, "name": "Living Room",      "use": "living"}),
        create("SP_HALL",           "Space", {"level": ref("L0_GROUND"), "x": 5.3, "y": 4.3, "name": "Hallway",          "use": "corridor"}),
        create("SP_WC",             "Space", {"level": ref("L0_GROUND"), "x": 7.4, "y": 1.3, "name": "Cloakroom WC",     "use": "bathroom"}),
        create("SP_STUDY",          "Space", {"level": ref("L0_GROUND"), "x": 9.7, "y": 1.3, "name": "Study",            "use": "office"}),
        create("SP_KITCHEN_DINING", "Space", {"level": ref("L0_GROUND"), "x": 8.7, "y": 5.6, "name": "Kitchen / Dining", "use": "kitchen"}),
    ]

    # Ground Openings
    ops += [
        opening("DOOR_FRONT",   "W_G_SOUTH", "door",   4.80, 0.00, 1.00, 2.15, "oakridge:door-front",   swing="right_in", open_angle=0.0),
        opening("WIN_LIVING_S", "W_G_SOUTH", "window", 1.00, 0.75, 2.20, 1.50, "oakridge:win-picture",  mullions_x=2, mullions_y=1),
        opening("WIN_WC_S",     "W_G_SOUTH", "window", 6.95, 1.15, 0.90, 1.10, "oakridge:win-bath",     mullions_x=1, mullions_y=0),
        opening("WIN_STUDY_S",  "W_G_SOUTH", "window", 9.00, 0.85, 1.40, 1.40, "oakridge:win-std",      mullions_x=1, mullions_y=1),
        opening("WIN_LIVING_W", "W_G_WEST",  "window", 3.20, 0.75, 2.20, 1.50, "oakridge:win-picture",  mullions_x=2, mullions_y=1),
        opening("WIN_LIVING_N", "W_G_NORTH", "window", 7.80, 0.65, 2.20, 1.60, "oakridge:win-picture",  mullions_x=2, mullions_y=1),
        opening("WIN_HALL_N",   "W_G_NORTH", "window", 5.10, 0.75, 1.20, 1.50, "oakridge:win-std",      mullions_x=1, mullions_y=1),
        opening("DOOR_PATIO_N", "W_G_NORTH", "door",   1.10, 0.00, 2.40, 2.20, "oakridge:door-patio",   swing="double", open_angle=0.0),
        opening("WIN_KITCH_E",  "W_G_EAST",  "window", 4.60, 0.95, 2.20, 1.30, "oakridge:win-picture",  mullions_x=2, mullions_y=1),
        # Internal doors
        opening("DOOR_LIVING",  "W_G_HALL_W",  "door", 0.50, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="left_in",  open_angle=0.25),
        opening("DOOR_WC",      "W_G_HALL_E",  "door", 0.85, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="right_in", open_angle=0.20),
        opening("DOOR_KITCH",   "W_G_HALL_E",  "door", 3.80, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="left_in",  open_angle=0.25),
        opening("DOOR_STUDY",   "W_G_KITCH_S", "door", 2.70, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="left_in",  open_angle=0.20),
    ]

    # ------------------------------------------------------------------ Multi-Flight Stair & Railing
    # 17 risers * 0.17647 m = 3.0 m, tread 0.285 m -> Blondel = 0.638 m in [0.60, 0.65]
    land_z = 3.0 * (9.0 / 17.0)
    ops += [
        create("STAIR_MAIN", "Stair", {
            "base": ref("L0_GROUND"),
            "top": ref("L1_FIRST"),
            "structure": "waist_slab",
            "waist_thickness": 0.18,
            "material": ref("MAT_TIMBER"),
        }),
        create("STAIR_F1", "StairFlight", {
            "stair": ref("STAIR_MAIN"),
            "x": 4.85, "y": 1.50, "z": 0.0,
            "angle": math.pi / 2.0,
            "width": 1.05,
            "riser_count": 9,
            "tread": 0.285,
        }),
        create("STAIR_LAND", "StairLanding", {
            "stair": ref("STAIR_MAIN"),
            "boundary": [4.32, 4.07, 5.38, 4.07, 5.38, 5.17, 4.32, 5.17],
            "elevation": land_z,
            "thickness": 0.18,
        }),
        create("STAIR_F2", "StairFlight", {
            "stair": ref("STAIR_MAIN"),
            "x": 4.85, "y": 5.17, "z": land_z,
            "angle": math.pi / 2.0,
            "width": 1.05,
            "riser_count": 8,
            "tread": 0.285,
        }),
        create("RAIL_STAIR", "Railing", {
            "stair": ref("STAIR_MAIN"),
            "side": "right",
            "height": 1.00,
            "post_spacing": 1.10,
            "rail_radius": 0.025,
            "material": ref("MAT_TIMBER"),
        }),
        create("RAIL_LANDING", "Railing", {
            "level": ref("L1_FIRST"),
            "path": [5.50, 1.40, 0.0, 5.50, 7.60, 0.0],
            "height": 1.00,
            "post_spacing": 1.10,
            "rail_radius": 0.025,
            "material": ref("MAT_TIMBER"),
        }),
    ]

    # ------------------------------------------------------------------ First Floor Walls & Attic Gables
    ops += [
        wall("W_1_SOUTH", "L1_FIRST", 0.0, 0.0, 11.0, 0.0, 2.9, "WT_EXT"),
        wall("W_1_EAST",  "L1_FIRST", 11.0, 0.0, 11.0, 8.6, 2.9, "WT_EXT"),
        wall("W_1_NORTH", "L1_FIRST", 11.0, 8.6, 0.0, 8.6, 2.9, "WT_EXT"),
        wall("W_1_WEST",  "L1_FIRST", 0.0, 8.6, 0.0, 0.0, 2.9, "WT_EXT"),
        # Gable infill walls on L2_ROOF clipped cleanly to ROOF_MAIN via top_attach
        wall("W_GABLE_EAST", "L2_ROOF", 11.0, 0.0, 11.0, 8.6, 3.2, "WT_EXT", top_attach=["ROOF_MAIN"]),
        wall("W_GABLE_WEST", "L2_ROOF", 0.0, 8.6, 0.0, 0.0, 3.2, "WT_EXT", top_attach=["ROOF_MAIN"]),
        wall("W_1_LAND_W", "L1_FIRST", 4.2, 0.0, 4.2, 8.6, 2.70, "WT_INT"),
        wall("W_1_LAND_E", "L1_FIRST", 6.4, 0.0, 6.4, 8.6, 2.70, "WT_INT"),
        wall("W_1_BED1_N", "L1_FIRST", 0.0, 5.8, 4.2, 5.8, 2.70, "WT_INT"),
        wall("W_1_BED3_N", "L1_FIRST", 6.4, 3.2, 11.0, 3.2, 2.70, "WT_INT"),
        wall("W_1_BATH_N", "L1_FIRST", 6.4, 5.0, 11.0, 5.0, 2.70, "WT_INT"),
    ]

    # First-Floor Spaces
    ops += [
        create("SP_BED1",    "Space", {"level": ref("L1_FIRST"), "x": 2.1, "y": 2.9, "name": "Bedroom 1 (Master)", "use": "bedroom"}),
        create("SP_ENSUITE", "Space", {"level": ref("L1_FIRST"), "x": 2.1, "y": 7.2, "name": "En-Suite",           "use": "bathroom"}),
        create("SP_LANDING", "Space", {"level": ref("L1_FIRST"), "x": 5.9, "y": 4.3, "name": "Landing",            "use": "corridor"}),
        create("SP_BED2",    "Space", {"level": ref("L1_FIRST"), "x": 8.7, "y": 6.8, "name": "Bedroom 2",          "use": "bedroom"}),
        create("SP_BATH",    "Space", {"level": ref("L1_FIRST"), "x": 8.7, "y": 4.1, "name": "Family Bathroom",    "use": "bathroom"}),
        create("SP_BED3",    "Space", {"level": ref("L1_FIRST"), "x": 8.7, "y": 1.6, "name": "Bedroom 3",          "use": "bedroom"}),
    ]

    # First-Floor Openings
    ops += [
        opening("WIN_BED1_S",    "W_1_SOUTH", "window", 1.00, 0.85, 2.20, 1.40, "oakridge:win-picture", mullions_x=2, mullions_y=1),
        opening("WIN_LAND_S",    "W_1_SOUTH", "window", 4.60, 0.85, 1.40, 1.40, "oakridge:win-std",     mullions_x=1, mullions_y=1),
        opening("WIN_BED3_S",    "W_1_SOUTH", "window", 8.00, 0.85, 1.80, 1.40, "oakridge:win-std",     mullions_x=2, mullions_y=1),
        opening("WIN_BED1_W",    "W_1_WEST",  "window", 4.80, 0.85, 1.60, 1.40, "oakridge:win-std",     mullions_x=1, mullions_y=1),
        opening("WIN_ENSUITE_N", "W_1_NORTH", "window", 8.30, 1.15, 1.20, 1.10, "oakridge:win-bath",    mullions_x=1, mullions_y=0),
        opening("WIN_LAND_N",    "W_1_NORTH", "window", 5.10, 0.85, 1.20, 1.40, "oakridge:win-std",     mullions_x=1, mullions_y=1),
        opening("WIN_BED2_N",    "W_1_NORTH", "window", 1.40, 0.85, 2.00, 1.40, "oakridge:win-picture", mullions_x=2, mullions_y=1),
        opening("WIN_BED2_E",    "W_1_EAST",  "window", 6.10, 0.85, 1.40, 1.40, "oakridge:win-std",     mullions_x=1, mullions_y=1),
        opening("WIN_BATH_E",    "W_1_EAST",  "window", 3.65, 1.15, 0.90, 1.10, "oakridge:win-bath",    mullions_x=1, mullions_y=0),
        opening("WIN_BED3_E",    "W_1_EAST",  "window", 0.90, 0.85, 1.40, 1.40, "oakridge:win-std",     mullions_x=1, mullions_y=1),
        # Internal doors
        opening("DOOR_BED1",    "W_1_LAND_W", "door", 0.45, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="left_in",  open_angle=0.25),
        opening("DOOR_ENSUITE", "W_1_BED1_N", "door", 2.50, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="right_in", open_angle=0.20),
        opening("DOOR_BED3",    "W_1_LAND_E", "door", 1.15, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="left_in",  open_angle=0.25),
        opening("DOOR_BATH",    "W_1_LAND_E", "door", 3.65, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="right_in", open_angle=0.20),
        opening("DOOR_BED2",    "W_1_LAND_E", "door", 6.70, 0.00, 0.90, 2.10, "oakridge:door-internal", swing="left_in",  open_angle=0.25),
    ]

    # ------------------------------------------------------------------ Structural Frame & Masonry Chimney
    ops += [
        # Porch columns + pad foundations + supports + header beam
        create("COL_PORCH_W", "Column", {
            "x": 4.00, "y": -1.35, "base": ref("L0_GROUND"), "top": ref("L1_FIRST"),
            "section_b": 0.20, "section_h": 0.20, "material": ref("MAT_STEEL"),
        }),
        create("COL_PORCH_E", "Column", {
            "x": 6.40, "y": -1.35, "base": ref("L0_GROUND"), "top": ref("L1_FIRST"),
            "section_b": 0.20, "section_h": 0.20, "material": ref("MAT_STEEL"),
        }),
        create("FND_PORCH_W", "Foundation", {
            "kind": "pad", "host": ref("COL_PORCH_W"),
            "width": 0.65, "depth": 0.25, "thickness": 0.25, "material": ref("MAT_CONCRETE"),
        }),
        create("FND_PORCH_E", "Foundation", {
            "kind": "pad", "host": ref("COL_PORCH_E"),
            "width": 0.65, "depth": 0.25, "thickness": 0.25, "material": ref("MAT_CONCRETE"),
        }),
        create("BEAM_PORCH", "Beam", {
            "level": ref("L1_FIRST"), "x1": 4.10, "y1": -1.35, "x2": 6.30, "y2": -1.35,
            "section_b": 0.20, "section_h": 0.24, "z_offset": 0.0, "material": ref("MAT_STEEL"),
        }),
        # Masonry chimney stack rising from foundation through ridge (clear of roof overhang at x=-0.50)
        create("CHIMNEY_STACK", "Column", {
            "x": -0.88, "y": 4.30, "base": ref("L0_GROUND"), "top": ref("L3_RIDGE"),
            "section_b": 0.64, "section_h": 0.96, "material": ref("MAT_CHIMNEY"),
        }),
        create("FND_CHIMNEY", "Foundation", {
            "kind": "pad", "host": ref("CHIMNEY_STACK"),
            "width": 1.10, "depth": 0.30, "thickness": 0.30, "material": ref("MAT_CONCRETE"),
        }),
        # Structural supports & loads
        create("SUP_PORCH_W", "Support", {
            "x": 4.00, "y": -1.35, "z": 0.0,
            "ux": True, "uy": True, "uz": True, "rx": True, "ry": True, "rz": True,
        }),
        create("SUP_PORCH_E", "Support", {
            "x": 6.40, "y": -1.35, "z": 0.0,
            "ux": True, "uy": True, "uz": True, "rx": True, "ry": True, "rz": True,
        }),
        create("SUP_CHIMNEY", "Support", {
            "x": -0.88, "y": 4.30, "z": 0.0,
            "ux": True, "uy": True, "uz": True, "rx": True, "ry": True, "rz": True,
        }),
        create("LOAD_PORCH_LINE", "LineLoad", {
            "host": ref("BEAM_PORCH"), "fx": 0.0, "fy": 0.0, "fz": -4000.0, "case": "dead",
        }),
        create("LOAD_FIRST_AREA", "AreaLoad", {
            "host": ref("SLAB_FIRST"), "pressure": 2000.0, "case": "live",
        }),
        create("COMB_ULS", "LoadCombination", {
            "name": "ULS_1", "cases": ["dead", "live"], "factors": [1.35, 1.50],
        }),
    ]

    # ------------------------------------------------------------------ Furniture, Sanitaryware & Services
    def furn(fid, level, x, y, angle, product, z_offset=0.0):
        props = {
            "level": ref(level), "x": x, "y": y, "angle": angle,
            "product": ref(product),
        }
        if z_offset != 0.0:
            props["z_offset"] = z_offset
        return create(fid, "Furniture", props)

    ops += [
        # Living Room
        furn("F_SOFA",       "L0_GROUND", 1.25, 4.30, math.pi / 2.0, "oakridge:sofa-3"),
        furn("F_ARMCHAIR",   "L0_GROUND", 2.55, 2.35, 0.30,          "oakridge:armchair-1"),
        furn("F_COFFEE",     "L0_GROUND", 2.45, 4.30, math.pi / 2.0, "oakridge:table-coffee"),
        furn("F_RAD_LIVING", "L0_GROUND", 2.10, 0.30, 0.0,           "oakridge:rad-panel", z_offset=0.15),
        furn("F_LUM_LIVING", "L0_GROUND", 2.10, 4.30, 0.0,           "oakridge:lum-pendant", z_offset=2.35),
        # Study
        furn("F_DESK",       "L0_GROUND", 9.70, 0.90, 0.0,           "oakridge:desk-study"),
        furn("F_CHAIR_STDY", "L0_GROUND", 9.70, 1.55, math.pi,       "oakridge:chair-dining"),
        # Ground WC
        furn("F_WC_G",       "L0_GROUND", 7.40, 0.65, 0.0,           "oakridge:wc-std"),
        furn("F_BASIN_G",    "L0_GROUND", 7.95, 1.60, -math.pi / 2.0, "oakridge:basin-std"),
        # Kitchen / Dining
        furn("F_KITCH_BASE", "L0_GROUND", 10.40, 5.60, math.pi / 2.0, "oakridge:kitchen-base"),
        furn("F_KITCH_WALL", "L0_GROUND", 10.55, 5.60, math.pi / 2.0, "oakridge:kitchen-wall", z_offset=1.45),
        furn("F_DINING_TBL", "L0_GROUND", 8.20, 6.20, 0.0,            "oakridge:table-dining"),
        furn("F_CHAIR_D1",   "L0_GROUND", 7.70, 5.40, 0.0,            "oakridge:chair-dining"),
        furn("F_CHAIR_D2",   "L0_GROUND", 8.70, 5.40, 0.0,            "oakridge:chair-dining"),
        furn("F_CHAIR_D3",   "L0_GROUND", 7.70, 7.00, math.pi,        "oakridge:chair-dining"),
        furn("F_CHAIR_D4",   "L0_GROUND", 8.70, 7.00, math.pi,        "oakridge:chair-dining"),
        furn("F_LUM_KITCH",  "L0_GROUND", 8.20, 6.20, 0.0,            "oakridge:lum-pendant", z_offset=2.35),
        # Bedroom 1 (Master)
        furn("F_BED1",       "L1_FIRST",  2.00, 2.80, math.pi / 2.0, "oakridge:bed-king"),
        furn("F_WARD_1",     "L1_FIRST",  2.10, 5.30, math.pi,       "oakridge:wardrobe-150"),
        furn("F_RAD_BED1",   "L1_FIRST",  2.10, 0.30, 0.0,           "oakridge:rad-panel", z_offset=0.15),
        # En-Suite
        furn("F_SHOWER_ES",  "L1_FIRST",  0.80, 7.80, 0.0,           "oakridge:shower-90"),
        furn("F_WC_ES",      "L1_FIRST",  2.20, 7.95, math.pi,       "oakridge:wc-std"),
        furn("F_BASIN_ES",   "L1_FIRST",  3.30, 7.95, math.pi,       "oakridge:basin-std"),
        # Family Bathroom
        furn("F_BATH_1",     "L1_FIRST",  9.75, 4.10, 0.0,           "oakridge:bath-170"),
        furn("F_WC_1",       "L1_FIRST",  7.60, 4.55, math.pi,       "oakridge:wc-std"),
        furn("F_BASIN_1",    "L1_FIRST",  8.50, 4.55, math.pi,       "oakridge:basin-std"),
        # Bedroom 2 & Bedroom 3
        furn("F_BED2",       "L1_FIRST",  8.90, 6.90, -math.pi / 2.0, "oakridge:bed-double"),
        furn("F_WARD_2",     "L1_FIRST",  7.40, 5.50, 0.0,            "oakridge:wardrobe-150"),
        furn("F_BED3",       "L1_FIRST",  8.90, 1.55, -math.pi / 2.0, "oakridge:bed-single"),
    ]

    # ------------------------------------------------------------------ MEP Systems & Ports
    # Cleanly placed in the East service zone (WC -> Kitchen -> Bathroom) with 0 clashes
    ops += [
        create("MEP_CW", "MepSystem", {
            "name": "Cold Water Supply", "service": "cold_water", "medium": "water",
            "density": 998.0, "viscosity": 0.001,
        }),
        create("P_CW_SRC",   "Port", {"system": ref("MEP_CW"), "x": 7.10, "y": 2.25, "z": 0.35, "kind": "source", "pressure": 300000.0}),
        create("P_CW_WC",    "Port", {"system": ref("MEP_CW"), "x": 7.40, "y": 1.05, "z": 0.35, "kind": "sink",   "flow": 0.00012}),
        create("P_CW_KITCH", "Port", {"system": ref("MEP_CW"), "x": 9.95, "y": 5.60, "z": 0.55, "kind": "sink",   "flow": 0.00020}),

        create("MEP_HW", "MepSystem", {
            "name": "Hot Water Supply", "service": "hot_water", "medium": "water",
            "density": 983.0, "viscosity": 0.00047,
        }),
        create("P_HW_SRC",   "Port", {"system": ref("MEP_HW"), "x": 7.10, "y": 2.35, "z": 0.50, "kind": "source", "pressure": 280000.0}),
        create("P_HW_KITCH", "Port", {"system": ref("MEP_HW"), "x": 9.95, "y": 5.85, "z": 0.55, "kind": "sink",   "flow": 0.00018}),

        create("MEP_DRAIN", "MepSystem", {
            "name": "Foul Drainage", "service": "drainage", "medium": "water",
            "density": 1000.0, "viscosity": 0.0012,
        }),
        create("P_DR_OUT",   "Port", {"system": ref("MEP_DRAIN"), "x": 7.10, "y": 2.15, "z": 0.15, "kind": "source", "pressure": 101325.0}),
        create("P_DR_WC",    "Port", {"system": ref("MEP_DRAIN"), "x": 7.40, "y": 1.15, "z": 0.15, "kind": "sink",   "flow": 0.00080}),

        create("MEP_HVAC", "MepSystem", {
            "name": "MVHR Supply Air", "service": "supply_air", "medium": "air",
            "density": 1.2, "viscosity": 1.81e-5,
        }),
        create("P_HVAC_AHU", "Port", {"system": ref("MEP_HVAC"), "x": 5.80, "y": 2.00, "z": 2.55, "kind": "source", "pressure": 150.0}),
        create("P_HVAC_LIV", "Port", {"system": ref("MEP_HVAC"), "x": 2.10, "y": 2.00, "z": 2.55, "kind": "sink",   "flow": 0.035}),

        # Electrical circuit
        create("MEP_ELEC", "MepSystem", {
            "name": "Ground Lighting & Sockets", "service": "heating", "medium": "air",
            "density": 1.2, "viscosity": 1.81e-5,
        }),
        create("P_EL_PANEL", "Port", {"system": ref("MEP_ELEC"), "x": 4.40, "y": 0.45, "z": 1.50, "kind": "source"}),
        create("P_EL_LIV",   "Port", {"system": ref("MEP_ELEC"), "x": 2.10, "y": 4.30, "z": 2.65, "kind": "sink"}),
        create("P_EL_KITCH", "Port", {"system": ref("MEP_ELEC"), "x": 8.20, "y": 6.20, "z": 2.65, "kind": "sink"}),
        create("CIRC_GROUND", "Circuit", {
            "panel": ref("P_EL_PANEL"),
            "voltage": 230.0,
            "loads": [ref("P_EL_LIV"), ref("P_EL_KITCH")],
            "load_watts": [450.0, 1200.0],
            "conductor_area": 2.5e-6,
            "resistivity": 1.68e-8,
            "length": 18.0,
        }),
    ]

    # ------------------------------------------------------------------ Dimension Points & Chains
    ops += [
        create("PT_SW", "Point", {"x": 0.0,  "y": 0.0, "z": 0.0}),
        create("PT_SB", "Point", {"x": 4.2,  "y": 0.0, "z": 0.0}),
        create("PT_SC", "Point", {"x": 6.4,  "y": 0.0, "z": 0.0}),
        create("PT_SE", "Point", {"x": 11.0, "y": 0.0, "z": 0.0}),
        create("PT_NW", "Point", {"x": 0.0,  "y": 8.6, "z": 0.0}),
        create("DIM_SOUTH_CHAIN", "Dimension", {
            "a": ref("PT_SW"), "b": ref("PT_SE"),
            "view": "plan:L0_GROUND@1.2", "offset": -1.2,
            "chain": [ref("PT_SW"), ref("PT_SB"), ref("PT_SC"), ref("PT_SE")],
        }),
        create("DIM_WEST_OVERALL", "Dimension", {
            "a": ref("PT_SW"), "b": ref("PT_NW"),
            "view": "plan:L0_GROUND@1.2", "offset": 1.2,
        }),
    ]

    return ops


def main() -> None:
    bim = find_bim()

    # Reset project store cleanly while preserving catalogs/, sheets/, build.py, README.md
    for fname in ("bim.sqlite", "bim.sqlite-wal", "bim.sqlite-shm", "doc.oplog"):
        p = HERE / fname
        if p.exists():
            p.unlink()

    run_bim(bim, ["init", str(HERE)])

    # Import all products from catalogs/oakridge/catalog.json
    cat_path = HERE / "catalogs" / "oakridge" / "catalog.json"
    cat = json.loads(cat_path.read_text())
    for prod in cat["products"]:
        run_bim(bim, ["catalog", "use", str(HERE), f"oakridge:{prod['sku']}"])

    # Apply all model ops
    ops = build_ops()
    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as tf:
        json.dump({"schema": 2, "ops": ops}, tf, indent=2)
        ops_path = tf.name
    try:
        run_bim(bim, ["apply", str(HERE), ops_path])
    finally:
        os.unlink(ops_path)

    # Route MEP systems orthogonally via `bim route`
    for sys_id in ("MEP_CW", "MEP_HW", "MEP_DRAIN", "MEP_HVAC"):
        run_bim(bim, ["route", str(HERE), "--system", sys_id, "--chase", "7.10,2.25"])

    run_bim(bim, ["commit", str(HERE), "-m", "Oakridge House v2 reference model"])
    print(f"Built Oakridge House in {HERE} ({len(ops)} ops + {len(cat['products'])} catalog products)")


if __name__ == "__main__":
    main()
