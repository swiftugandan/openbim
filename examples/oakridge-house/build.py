#!/usr/bin/env python3
"""Reproducible bim-sdk generator for Oakridge House (OpenBIM schema 4 reference model).

Usage:
  python3 examples/oakridge-house/build.py
"""
from __future__ import annotations

import json
import math
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent

# Import typed zero-dependency Python authoring SDK directly from the repo.
SDK_DIR = REPO / "crates" / "bim-sdk" / "python"
if str(SDK_DIR) not in sys.path:
    sys.path.insert(0, str(SDK_DIR))

from bim_sdk import (  # noqa: E402
    ConstraintKind,
    DisplayUnits,
    FoundationKind,
    GridBubbles,
    HatchPattern,
    LandingSupport,
    LayerRole,
    MepMedium,
    MepService,
    OpeningKind,
    PanelStyle,
    PortKind,
    ProjectBuilder,
    RailingSide,
    RoofFraming,
    SectionDir,
    StairStructure,
    Swing,
    Texture,
    rect_boundary,
    translation_mat4,
)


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


def run_bim(bim: str, args: list[str]) -> str:
    proc = subprocess.run([bim, *args], capture_output=True, text=True)
    if proc.returncode != 0:
        raise RuntimeError(
            f"bim {' '.join(args)} failed (exit {proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return proc.stdout


def build_model() -> ProjectBuilder:
    b = ProjectBuilder()

    # ------------------------------------------------------------------ Phases & Design Options
    ph_existing = b.phase("PH_EXISTING", "Existing", 0)
    ph_renov = b.phase("PH_RENOVATION", "Renovation", 1)
    ph_ext = b.phase("PH_EXTENSION", "Extension", 2)

    opt_garden = b.design_option("OPT_GARDEN_ROOM", "Garden Room Extension", "RearExtension", is_primary=True)
    opt_conserv = b.design_option("OPT_CONSERVATORY", "Glazed Conservatory", "RearExtension", is_primary=False)

    # ------------------------------------------------------------------ 4D Schedule Tasks (WBS DAG)
    t_sub = b.schedule_task("T_SUB", "1.0", "Substructure & Earthworks", 0.0, 12.0)
    t_frame = b.schedule_task("T_FRAME", "2.0", "Superstructure & Envelope", 12.0, 28.0, predecessors=[t_sub])
    t_roof = b.schedule_task("T_ROOF", "3.0", "Roof, Chimney & Extension", 40.0, 18.0, predecessors=[t_frame])
    t_mep = b.schedule_task("T_MEP", "4.0", "MEP Systems & Distribution", 44.0, 16.0, predecessors=[t_frame])
    t_fin = b.schedule_task("T_FIN", "5.0", "Interiors, Finishes & Handover", 60.0, 20.0, predecessors=[t_roof, t_mep])

    # ------------------------------------------------------------------ Materials
    # Join priority bands: steel/timber/frame 800 > brick/slate/stone/lintel 750 >
    # insulation 700 > structural slabs 600 > blockwork/stud 400-500 > plaster 200 > earth 100.
    m_grass = b.material(
        "MAT_GRASS", "Meadow grass",
        join_priority=100, base_color="#5d8242", roughness=0.94,
        texture=Texture.GRASS, texture_scale=2.5,
        hatch_pattern=HatchPattern.SOLID, cut_color="#5c4a38",
        solar_absorptance=0.72, embodied_carbon=0.0, cost_rate=12.0,
    )
    m_brick = b.material(
        "MAT_BRICK", "Facing brickwork",
        density=1900.0, conductivity=0.77, fc=12e6, join_priority=750,
        base_color="#a34c35", roughness=0.85,
        texture=Texture.BRICK, texture_scale=0.85,
        hatch_pattern=HatchPattern.BRICK, cut_color="#7c3726",
        acoustic_rw=48.0, solar_absorptance=0.68,
        embodied_carbon=0.22, cost_rate=240.0,
    )
    m_insul = b.material(
        "MAT_INSUL", "Mineral wool cavity insulation",
        density=45.0, conductivity=0.035, join_priority=700,
        base_color="#e8c85a", roughness=0.92,
        texture=Texture.NONE, hatch_pattern=HatchPattern.INSULATION, cut_color="#b8962e",
        embodied_carbon=1.10, cost_rate=95.0,
    )
    m_block = b.material(
        "MAT_BLOCK", "Aerated concrete blockwork",
        density=1400.0, conductivity=0.51, fc=7.5e6, join_priority=500,
        base_color="#a8a6a1", roughness=0.88,
        texture=Texture.CONCRETE, texture_scale=1.5,
        hatch_pattern=HatchPattern.CONCRETE, cut_color="#666666",
        acoustic_rw=45.0, embodied_carbon=0.14, cost_rate=140.0,
    )
    m_plaster = b.material(
        "MAT_PLASTER", "Gypsum skim plaster",
        density=1000.0, conductivity=0.40, join_priority=200,
        base_color="#f5f2eb", roughness=0.90,
        texture=Texture.PLASTER, texture_scale=1.5,
        hatch_pattern=HatchPattern.SOLID, cut_color="#d6d1c6",
        embodied_carbon=0.12, cost_rate=65.0,
    )
    m_gypsum = b.material(
        "MAT_GYPSUM", "Gypsum plasterboard",
        density=800.0, conductivity=0.25, join_priority=200,
        base_color="#f5f2eb", roughness=0.90,
        texture=Texture.PLASTER, texture_scale=1.5,
        hatch_pattern=HatchPattern.SOLID, cut_color="#d6d1c6",
        embodied_carbon=0.18, cost_rate=55.0,
    )
    m_stud = b.material(
        "MAT_STUD_INSUL", "Insulated timber stud core",
        density=40.0, conductivity=0.022, fc=5.0e6, join_priority=400,
        base_color="#d4b88c", roughness=0.90,
        texture=Texture.NONE, hatch_pattern=HatchPattern.INSULATION, cut_color="#b89b6e",
        embodied_carbon=0.40, cost_rate=110.0,
    )
    m_concrete = b.material(
        "MAT_CONCRETE", "C30/37 structural concrete",
        density=2400.0, conductivity=1.65, E=30e9, G=12.5e9, fy=30e6, fc=30e6,
        bearing_capacity=150000.0, join_priority=600,
        base_color="#8c9196", roughness=0.85,
        texture=Texture.CONCRETE, texture_scale=2.0,
        hatch_pattern=HatchPattern.CONCRETE, cut_color="#747a80",
        embodied_carbon=0.13, cost_rate=185.0,
    )
    m_slab_oak = b.material(
        "MAT_SLAB_OAK", "Timber floor deck",
        density=700.0, conductivity=0.15, fc=20e6, join_priority=600,
        base_color="#b58b60", roughness=0.48,
        texture=Texture.WOOD, texture_scale=1.2,
        hatch_pattern=HatchPattern.WOOD, cut_color="#8a6844",
        embodied_carbon=0.18, cost_rate=260.0,
    )
    m_roof = b.material(
        "MAT_ROOF_INSUL", "Insulated Welsh slate roof build-up",
        density=120.0, conductivity=0.036, join_priority=750,
        base_color="#3d4652", roughness=0.62,
        texture=Texture.SLATE, texture_scale=0.90,
        hatch_pattern=HatchPattern.ANSI31, cut_color="#313842",
        solar_absorptance=0.78, embodied_carbon=0.35, cost_rate=310.0,
    )
    m_porch_roof = b.material(
        "MAT_PORCH_ROOF", "PIR-insulated slate canopy",
        density=110.0, conductivity=0.022, join_priority=750,
        base_color="#3d4652", roughness=0.62,
        texture=Texture.SLATE, texture_scale=0.90,
        hatch_pattern=HatchPattern.ANSI31, cut_color="#313842",
        solar_absorptance=0.76, embodied_carbon=0.38, cost_rate=290.0,
    )
    m_vault_roof = b.material(
        "MAT_ZINC_VAULT", "Standing-seam titanium zinc warm roof",
        density=7100.0, conductivity=0.024, join_priority=750,
        base_color="#64748b", roughness=0.38, metallic=0.72,
        texture=Texture.NONE, hatch_pattern=HatchPattern.STEEL, cut_color="#475569",
        solar_absorptance=0.52, embodied_carbon=1.90, cost_rate=420.0,
    )
    m_glass = b.material(
        "MAT_GLASS", "Triple low-E glazing",
        density=2500.0, conductivity=1.0,
        base_color="#b8d8e8", roughness=0.08, metallic=0.05, transmission=0.78,
        texture=Texture.NONE, hatch_pattern=HatchPattern.GLASS,
        shgc=0.46, acoustic_rw=38.0, embodied_carbon=0.85, cost_rate=680.0,
    )
    m_frame = b.material(
        "MAT_FRAME", "Anthracite powder-coated aluminium",
        density=2700.0, conductivity=160.0, join_priority=800,
        base_color="#334155", roughness=0.38, metallic=0.35,
        texture=Texture.NONE, hatch_pattern=HatchPattern.SOLID, cut_color="#242e3b",
        embodied_carbon=6.20, cost_rate=1200.0,
    )
    m_timber = b.material(
        "MAT_TIMBER", "C24 structural oak / softwood",
        density=650.0, conductivity=0.14, E=12e9, G=7.5e8, fy=24e6, fc=24e6,
        join_priority=800, base_color="#8f623d", roughness=0.55,
        texture=Texture.WOOD, texture_scale=1.2,
        hatch_pattern=HatchPattern.WOOD, cut_color="#6c482c",
        embodied_carbon=0.28, cost_rate=480.0,
    )
    m_steel = b.material(
        "MAT_STEEL", "S275 structural steel",
        density=7850.0, conductivity=50.0, E=210e9, G=81e9, fy=275e6,
        join_priority=800, base_color="#475569", roughness=0.32, metallic=0.85,
        texture=Texture.NONE, hatch_pattern=HatchPattern.STEEL, cut_color="#364150",
        embodied_carbon=1.55, cost_rate=2200.0,
    )
    m_chimney = b.material(
        "MAT_CHIMNEY", "Chimney stack brickwork",
        density=1900.0, conductivity=0.77, E=12e9, G=5e9, fy=10e6, fc=12e6,
        join_priority=750, base_color="#8f402d", roughness=0.86,
        texture=Texture.BRICK, texture_scale=0.85,
        hatch_pattern=HatchPattern.BRICK, cut_color="#6e3021",
        embodied_carbon=0.22, cost_rate=270.0,
    )
    m_stone = b.material(
        "MAT_STONE", "Reconstituted Bath stone",
        density=2200.0, conductivity=1.30, fc=20e6, join_priority=750,
        base_color="#d6ccb6", roughness=0.82,
        texture=Texture.CONCRETE, texture_scale=1.0,
        hatch_pattern=HatchPattern.CONCRETE, cut_color="#a89f8c",
        embodied_carbon=0.16, cost_rate=360.0,
    )
    m_lintel = b.material(
        "MAT_LINTEL", "Soldier course brick lintel",
        density=1900.0, conductivity=0.77, fc=12e6, join_priority=750,
        base_color="#8a3c29", roughness=0.86,
        texture=Texture.BRICK, texture_scale=0.45,
        hatch_pattern=HatchPattern.BRICK, cut_color="#6b2d1e",
        embodied_carbon=0.22, cost_rate=290.0,
    )
    m_fascia = b.material(
        "MAT_FASCIA", "Painted timber fascia & soffit",
        density=600.0, conductivity=0.13, join_priority=750,
        base_color="#ece9e1", roughness=0.62,
        texture=Texture.WOOD, texture_scale=1.2,
        hatch_pattern=HatchPattern.WOOD, cut_color="#c8c4bb",
        embodied_carbon=0.30, cost_rate=220.0,
    )
    m_gutter = b.material(
        "MAT_GUTTER", "Anthracite cast aluminium gutter",
        density=2700.0, conductivity=160.0, join_priority=800,
        base_color="#2b333e", roughness=0.36, metallic=0.65,
        texture=Texture.NONE, hatch_pattern=HatchPattern.SOLID, cut_color="#1f262e",
        embodied_carbon=6.20, cost_rate=950.0,
    )
    b.material(
        "MAT_COPPER", "Copper water pipe",
        density=8960.0, conductivity=380.0,
        base_color="#b87333", roughness=0.35, metallic=0.85,
        texture=Texture.NONE, embodied_carbon=3.80, cost_rate=1800.0,
    )
    b.material(
        "MAT_PVC", "uPVC soil & waste pipe",
        density=1400.0, conductivity=0.19,
        base_color="#475569", roughness=0.45,
        texture=Texture.NONE, embodied_carbon=2.50, cost_rate=420.0,
    )
    b.material(
        "MAT_DUCT", "Galvanised steel duct",
        density=7850.0, conductivity=50.0,
        base_color="#94a3b8", roughness=0.35, metallic=0.75,
        texture=Texture.NONE, embodied_carbon=2.00, cost_rate=900.0,
    )
    b.material(
        "MAT_CONDUIT", "Electrical containment conduit",
        density=7850.0, conductivity=50.0,
        base_color="#c99220", roughness=0.42, metallic=0.60,
        texture=Texture.NONE, embodied_carbon=2.00, cost_rate=600.0,
    )

    # ------------------------------------------------------------------ Site & GradingPad
    site = b.site(
        "SITE_OAKRIDGE",
        name="Oakridge House — Café Terrace Plot",
        ground_elevation=-0.30,
        true_north_angle=0.2618,
        display_units=DisplayUnits.MM,
        crs="EPSG:27700",
        survey_point=[530210.0, 180420.0, 14.5],
        project_base_point=[0.0, 0.0, 0.0, 0.2618],
        latitude=51.5074,
        longitude=-0.1278,
        earth_depth=1.5,
        terrain_vertices=[
            (-9.0, -9.0, -0.36),
            (23.0, -9.0, -0.36),
            (23.0, 18.0, -0.32),
            (-9.0, 18.0, -0.32),
        ],
        terrain_triangles=[(0, 1, 2), (0, 2, 3)],
        material=m_grass,
    )
    b.grading_pad(
        "GP_HOUSE",
        site=site,
        elevation=-0.34,
        boundary=rect_boundary(-1.8, -2.6, 17.8, 12.2),
        batter_slope=2.0,
    ).phase_created(ph_existing).wbs_task(t_sub)

    # ------------------------------------------------------------------ Levels
    # Slightly wider landing bay (GRID_C = 7.1, GRID_D = 11.7) keeps SP_LANDING clear turning
    # circle >= 1.50 m even alongside the stair void while preserving generous room widths.
    l0 = b.level("L0_GROUND", 0.0, name="Ground Floor")
    l1 = b.level("L1_FIRST", 3.0, name="First Floor")
    l2 = b.level("L2_ROOF", 5.9, name="Roof Eaves")
    b.level("L3_RIDGE", 9.2, name="Ridge")

    # ------------------------------------------------------------------ Structural Grids
    g_a = b.grid("GRID_A", "A", (0.0, -2.4), (0.0, 12.2), bubbles=GridBubbles.BOTH)
    g_b = b.grid("GRID_B", "B", (4.2, -2.4), (4.2, 12.2), bubbles=GridBubbles.BOTH)
    g_c = b.grid("GRID_C", "C", (7.1, -2.4), (7.1, 12.2), bubbles=GridBubbles.BOTH)
    g_d = b.grid("GRID_D", "D", (11.7, -2.4), (11.7, 12.2), bubbles=GridBubbles.BOTH)
    g_1 = b.grid("GRID_1", "1", (-2.0, 0.0), (17.5, 0.0), bubbles=GridBubbles.BOTH)
    b.grid("GRID_2", "2", (-2.0, 2.6), (17.5, 2.6), bubbles=GridBubbles.BOTH)
    b.grid("GRID_3", "3", (-2.0, 5.8), (17.5, 5.8), bubbles=GridBubbles.BOTH)
    g_4 = b.grid("GRID_4", "4", (-2.0, 8.6), (17.5, 8.6), bubbles=GridBubbles.BOTH)

    # ------------------------------------------------------------------ WallTypes
    wt_ext = (
        b.wall_type("WT_EXT")
        .layer(0.015, m_plaster, LayerRole.FINISH_INT)
        .layer(0.10, m_block, LayerRole.CORE)
        .layer(0.14, m_insul, LayerRole.INSULATION)
        .layer(0.10, m_brick, LayerRole.CLADDING)
    )
    wt_int = (
        b.wall_type("WT_INT")
        .layer(0.015, m_gypsum, LayerRole.FINISH_INT)
        .layer(0.09, m_stud, LayerRole.CORE)
        .layer(0.015, m_gypsum, LayerRole.FINISH_INT)
    )

    # ------------------------------------------------------------------ Roofs & Chimney Coordinates
    # Flush masonry chimney inside West gable wall: x in [0.1775, 0.8175], y in [3.82, 4.78].
    # Auto-voids in HostInterfaceGraph carve ROOF_MAIN, SLAB_GROUND, SLAB_FIRST, SLAB_CEILING.
    ch_x, ch_y, ch_w, ch_d = 0.4975, 4.30, 0.64, 0.96

    roof_main = b.roof(
        "ROOF_MAIN", l2,
        covering="oakridge:roof-slate",
        material=m_roof,
        fascia_depth=0.20,
        soffit_width=0.30,
        bargeboard_depth=0.20,
        gutter=True,
        ridge_cap=True,
        downpipe=True,
        fascia_material=m_fascia,
        soffit_material=m_fascia,
        gutter_material=m_gutter,
        framing=RoofFraming.TRUSSES,
        rafter_spacing=0.60,
        rafter_depth=0.15,
        framing_material=m_timber,
    ).phase_created(ph_existing).wbs_task(t_roof)

    b.roof_plane(
        "RP_SOUTH", roof_main,
        boundary=rect_boundary(-0.50, -0.50, 12.20, 4.30),
        slope=0.60, angle=math.pi / 2.0, thickness=0.30,
        eave_elevation=0.16,
    ).phase_created(ph_existing).wbs_task(t_roof)
    b.roof_plane(
        "RP_NORTH", roof_main,
        boundary=rect_boundary(-0.50, 4.30, 12.20, 9.10),
        slope=0.60, angle=-math.pi / 2.0, thickness=0.30,
        eave_elevation=3.04,
    ).phase_created(ph_existing).wbs_task(t_roof)

    roof_porch = b.roof(
        "ROOF_PORCH", l1,
        covering="oakridge:roof-slate",
        material=m_porch_roof,
        fascia_depth=0.14,
        soffit_width=0.0,
        bargeboard_depth=0.14,
        gutter=True,
        ridge_cap=False,
        downpipe=False,
        fascia_material=m_fascia,
        soffit_material=m_fascia,
        gutter_material=m_gutter,
    ).phase_created(ph_existing).wbs_task(t_roof)
    b.roof_plane(
        "RP_PORCH", roof_porch,
        boundary=rect_boundary(3.75, -1.65, 6.65, -0.1775),
        slope=0.30, angle=math.pi / 2.0, thickness=0.16,
        eave_elevation=0.0,
    ).phase_created(ph_existing).wbs_task(t_roof)

    # ------------------------------------------------------------------ Slabs (NO manual SlabOpening/RoofOpening!)
    slab_g = b.slab(
        "SLAB_GROUND", l0, rect_boundary(-0.18, -0.18, 11.88, 8.78), 0.30,
        material=m_concrete, finish_top="oakridge:fin-oak",
    ).phase_created(ph_existing).wbs_task(t_sub)
    b.slab(
        "SLAB_PORCH", l0, rect_boundary(3.80, -1.55, 6.60, -0.18), 0.20,
        material=m_concrete,
    ).phase_created(ph_existing).wbs_task(t_sub)
    b.slab(
        "SLAB_PATIO", l0, rect_boundary(0.0, 8.78, 11.70, 11.40), 0.18,
        material=m_concrete,
    ).phase_created(ph_existing).wbs_task(t_sub)
    slab_1 = b.slab(
        "SLAB_FIRST", l1, rect_boundary(0.0, 0.0, 11.70, 8.60), 0.25,
        material=m_slab_oak,
        finish_top="oakridge:fin-oak", finish_bottom="oakridge:fin-ceiling",
    ).phase_created(ph_existing).wbs_task(t_frame)
    b.slab(
        "SLAB_CEILING", l2, rect_boundary(0.18, 0.18, 11.52, 8.42), 0.20,
        material=m_gypsum, finish_bottom="oakridge:fin-ceiling",
    ).phase_created(ph_existing).wbs_task(t_roof)

    # ------------------------------------------------------------------ Wall & Opening helpers
    exterior_walls: set[str] = set()

    def add_wall(
        wid: str,
        level,
        start: tuple[float, float],
        end: tuple[float, float],
        height: float,
        wtype,
        *,
        is_ext: bool = False,
        top_attach=None,
        grid_a=None,
        grid_b=None,
        arc_bulge: float | None = None,
        top_profile: list[tuple[float, float]] | None = None,
        phase=ph_existing,
        option=None,
        task=t_frame,
        fire_rating: str | None = None,
    ):
        if is_ext:
            exterior_walls.add(wid)
        h = b.wall(
            wid, level, start, end, height, wtype,
            top_attach=top_attach,
            grid_a=grid_a,
            grid_b=grid_b,
            arc_bulge=arc_bulge,
            top_profile=top_profile,
            finish_left="oakridge:fin-plaster",
            finish_right=None if is_ext else "oakridge:fin-plaster",
            fire_rating=fire_rating,
        ).phase_created(phase).wbs_task(task)
        if option is not None:
            h.design_option(option)
        return h

    def add_opening(
        oid: str,
        tag: str,
        host,
        kind: OpeningKind,
        offset: float,
        sill: float,
        width: float,
        height: float,
        product: str,
        *,
        phase=ph_existing,
        option=None,
        **extra,
    ):
        is_ext = host.id in exterior_walls
        kwargs = dict(
            tag=tag,
            product=product,
            frame_depth=0.355 if is_ext else 0.12,
            frame_material=m_frame,
            glass_material=m_glass,
            leaf_material=m_timber,
        )
        if is_ext and kind == OpeningKind.WINDOW:
            kwargs.update(
                casement_sash=True,
                sill_projection=0.06,
                sill_material=m_stone,
                lintel=True,
                lintel_height=0.215,
                lintel_material=m_lintel,
            )
        elif is_ext and kind == OpeningKind.DOOR:
            kwargs.update(
                lintel=True,
                lintel_height=0.215,
                lintel_material=m_lintel,
            )
        kwargs.update(extra)
        h = b.opening(oid, host, kind, offset, sill, width, height, **kwargs).phase_created(phase)
        if option is not None:
            h.design_option(option)
        return h

    # ------------------------------------------------------------------ Ground Floor Walls
    wg_south = add_wall("W_G_SOUTH", l0, (0.0, 0.0), (11.7, 0.0), 3.00, wt_ext, is_ext=True, grid_a=g_1)
    wg_east = add_wall("W_G_EAST", l0, (11.7, 0.0), (11.7, 8.6), 3.00, wt_ext, is_ext=True, grid_a=g_d)
    wg_north = add_wall("W_G_NORTH", l0, (11.7, 8.6), (0.0, 8.6), 3.00, wt_ext, is_ext=True, grid_a=g_4)
    wg_west = add_wall("W_G_WEST", l0, (0.0, 8.6), (0.0, 0.0), 3.00, wt_ext, is_ext=True, grid_a=g_a)
    wg_hall_w = add_wall("W_G_HALL_W", l0, (4.2, 0.0), (4.2, 8.6), 2.50, wt_int, grid_a=g_b)
    wg_hall_e = add_wall("W_G_HALL_E", l0, (7.1, 0.0), (7.1, 8.6), 2.50, wt_int, grid_a=g_c)
    wg_kitch_s = add_wall("W_G_KITCH_S", l0, (7.1, 2.6), (11.7, 2.6), 2.50, wt_int, phase=ph_renov)
    add_wall("W_G_WC_E", l0, (9.1, 0.0), (9.1, 2.6), 2.50, wt_int, phase=ph_renov)

    # Strip foundations under exterior walls
    for fid, host in (
        ("FND_SOUTH", wg_south),
        ("FND_EAST", wg_east),
        ("FND_NORTH", wg_north),
        ("FND_WEST", wg_west),
    ):
        b.foundation(
            fid, FoundationKind.STRIP, host, width=0.60, depth=0.30, thickness=0.30, material=m_concrete,
        ).phase_created(ph_existing).wbs_task(t_sub)

    # Live parametric constraints binding walls & grids
    b.constraint("C_WEST_ON_A", ConstraintKind.ALIGN_GRID, wg_west, b=g_a)
    b.constraint("C_SOUTH_ON_1", ConstraintKind.ALIGN_GRID, wg_south, b=g_1)
    b.constraint("C_NS_PARALLEL", ConstraintKind.PARALLEL, wg_south, b=wg_north)
    b.constraint("C_EW_PERP", ConstraintKind.PERPENDICULAR, wg_south, b=wg_east)
    b.constraint("C_HALL_SPAN", ConstraintKind.DISTANCE, wg_hall_w, b=wg_hall_e, value=2.90)

    # Ground Spaces
    b.space("SP_LIVING", l0, (2.4, 4.3), "Living Room", use="living")
    b.space("SP_HALL", l0, (6.2, 4.3), "Hallway", use="corridor")
    b.space("SP_WC", l0, (8.1, 1.3), "Cloakroom WC", use="bathroom")
    b.space("SP_STUDY", l0, (10.4, 1.3), "Study — Café View", use="office")
    b.space("SP_KITCHEN_DINING", l0, (9.4, 5.6), "Kitchen / Dining", use="kitchen")

    # Ground Openings
    add_opening("DOOR_FRONT", "D01", wg_south, OpeningKind.DOOR, 4.80, 0.00, 1.00, 2.15, "oakridge:door-front",
                swing=Swing.RIGHT_IN, open_angle=0.0, panel_style=PanelStyle.HALF_GLAZED, glazing_ratio=0.25)
    add_opening("DOOR_PATIO_N", "D02", wg_north, OpeningKind.DOOR, 1.10, 0.00, 2.40, 2.20, "oakridge:door-patio",
                swing=Swing.DOUBLE, open_angle=0.0, panel_style=PanelStyle.FRENCH, glazing_ratio=0.65)
    add_opening("WIN_LIVING_S", "W01", wg_south, OpeningKind.WINDOW, 1.00, 0.75, 2.20, 1.50, "oakridge:win-picture", mullions_x=2, mullions_y=1)
    add_opening("WIN_WC_S", "W02", wg_south, OpeningKind.WINDOW, 7.65, 1.15, 0.90, 1.10, "oakridge:win-bath", mullions_x=1, mullions_y=0)
    add_opening("WIN_STUDY_S", "W03", wg_south, OpeningKind.WINDOW, 9.70, 0.85, 1.40, 1.40, "oakridge:win-std", mullions_x=1, mullions_y=1)
    add_opening("WIN_LIVING_W", "W04", wg_west, OpeningKind.WINDOW, 5.20, 0.75, 2.20, 1.50, "oakridge:win-picture", mullions_x=2, mullions_y=1)
    add_opening("WIN_LIVING_N", "W05", wg_north, OpeningKind.WINDOW, 8.50, 0.65, 2.20, 1.60, "oakridge:win-picture", mullions_x=2, mullions_y=1)
    add_opening("WIN_HALL_N", "W06", wg_north, OpeningKind.WINDOW, 5.45, 0.75, 1.20, 1.50, "oakridge:win-std", mullions_x=1, mullions_y=1)
    add_opening("WIN_KITCH_E", "W07", wg_east, OpeningKind.WINDOW, 4.60, 0.95, 2.20, 1.30, "oakridge:win-picture", mullions_x=2, mullions_y=1)
    add_opening("DOOR_LIVING", "D03", wg_hall_w, OpeningKind.DOOR, 0.50, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.LEFT_IN, open_angle=0.25, panel_style=PanelStyle.SOLID, glazing_ratio=0.0)
    add_opening("DOOR_WC", "D04", wg_hall_e, OpeningKind.DOOR, 0.85, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.RIGHT_IN, open_angle=0.20, panel_style=PanelStyle.SOLID, glazing_ratio=0.0, phase=ph_renov)
    add_opening("DOOR_KITCH", "D05", wg_hall_e, OpeningKind.DOOR, 3.80, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.LEFT_IN, open_angle=0.25, panel_style=PanelStyle.SOLID, glazing_ratio=0.0)
    add_opening("DOOR_STUDY", "D06", wg_kitch_s, OpeningKind.DOOR, 2.70, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.LEFT_IN, open_angle=0.20, panel_style=PanelStyle.SOLID, glazing_ratio=0.0, phase=ph_renov)

    # ------------------------------------------------------------------ Extension: Curved Arc Wall, Sloped Slab & Barrel-Vault Roof
    # Positioned east of main roof eaves (x >= 12.80 > 12.20) for zero clash.
    # Exact circular-arc apse for W_EXT_ARC_E: chord (16.40, 2.20) -> (16.40, 6.80), bulge = -0.35 (bows east).
    ext_y0, ext_y1 = 2.20, 6.80
    ext_x0, ext_x1 = 12.80, 16.40
    ext_bulge = -0.35
    ext_c = 0.5 * (ext_y1 - ext_y0)
    ext_abs_b = abs(ext_bulge)
    ext_r = (ext_c * ext_c + ext_abs_b * ext_abs_b) / (2.0 * ext_abs_b)
    ext_cx = ext_x1 - (ext_c * ext_c - ext_abs_b * ext_abs_b) / (2.0 * ext_abs_b)
    ext_cy = 0.5 * (ext_y0 + ext_y1)
    ext_a0 = math.atan2(ext_y0 - ext_cy, ext_x1 - ext_cx)
    ext_theta = 4.0 * math.atan(ext_abs_b / ext_c)

    def ext_arc_pt(t: float, r_offset: float = 0.0) -> tuple[float, float]:
        ang = ext_a0 + t * ext_theta
        rr = ext_r + r_offset
        return (ext_cx + rr * math.cos(ang), ext_cy + rr * math.sin(ang))

    # Matching curved east edge for SLAB_GARDEN
    garden_slab_pts: list[tuple[float, float]] = [(ext_x0, ext_y0)]
    for k in range(17):
        garden_slab_pts.append(ext_arc_pt(k / 16.0))
    garden_slab_pts.append((ext_x0, ext_y1))
    b.slab(
        "SLAB_GARDEN", l0, garden_slab_pts, 0.22,
        slope=0.02, slope_angle=math.pi / 2.0,
        material=m_concrete,
    ).phase_created(ph_ext).design_option(opt_garden).wbs_task(t_roof)

    # N-S barrel-vault zinc roof overhanging all four walls (including curved east apse)
    vault_y0, vault_y1 = 1.92, 7.08
    vault_x0 = 12.55
    vault_r = 4.50
    vault_eave = 2.65
    vault_mid = 0.5 * (vault_y0 + vault_y1)
    vault_half = 0.5 * (vault_y1 - vault_y0)
    vault_h_spring = math.sqrt(vault_r * vault_r - vault_half * vault_half)

    def vault_z_under(y: float) -> float:
        dy = max(-vault_r, min(vault_r, y - vault_mid))
        return vault_eave + math.sqrt(max(0.0, vault_r * vault_r - dy * dy)) - vault_h_spring

    roof_r = ext_r + 0.45  # +0.15 m outer wall face + 0.30 m eave overhang
    ra0 = math.asin(max(-1.0, min(1.0, (vault_y0 - ext_cy) / roof_r)))
    ra1 = math.asin(max(-1.0, min(1.0, (vault_y1 - ext_cy) / roof_r)))
    vault_poly: list[tuple[float, float]] = [(vault_x0, vault_y0)]
    for k in range(17):
        ang = ra0 + (ra1 - ra0) * (k / 16.0)
        vault_poly.append((ext_cx + roof_r * math.cos(ang), ext_cy + roof_r * math.sin(ang)))
    vault_poly.append((vault_x0, vault_y1))

    roof_vault = b.roof(
        "ROOF_VAULT", l0,
        material=m_vault_roof,
        fascia_depth=0.0,
        soffit_width=0.0,
        bargeboard_depth=0.0,
        gutter=False,
        ridge_cap=False,
        downpipe=False,
    ).phase_created(ph_ext).design_option(opt_garden).wbs_task(t_roof)
    b.roof_plane(
        "RP_VAULT", roof_vault,
        boundary=vault_poly,
        slope=0.0, angle=math.pi / 2.0, thickness=0.18,
        eave_elevation=vault_eave,
        vault_radius=vault_r,
    ).phase_created(ph_ext).design_option(opt_garden).wbs_task(t_roof)

    # Profiled lunette tops tuck cleanly beneath the barrel-vault soffit (zero gaps, zero clash).
    west_profile = [
        (k / 24.0, vault_z_under(ext_y1 + (ext_y0 - ext_y1) * (k / 24.0)) - 0.030)
        for k in range(25)
    ]
    arc_profile = [
        (k / 24.0, vault_z_under(ext_arc_pt(k / 24.0)[1]) - 0.040)
        for k in range(25)
    ]
    wg_ext_s = add_wall("W_EXT_SOUTH", l0, (ext_x0, ext_y0), (ext_x1, ext_y0), 2.69, wt_ext, is_ext=True, phase=ph_ext, option=opt_garden, task=t_roof)
    add_wall(
        "W_EXT_ARC_E", l0, (ext_x1, ext_y0), (ext_x1, ext_y1), 2.80, wt_ext, is_ext=True,
        arc_bulge=ext_bulge, top_profile=arc_profile, phase=ph_ext, option=opt_garden, task=t_roof,
    )
    wg_ext_n = add_wall("W_EXT_NORTH", l0, (ext_x1, ext_y1), (ext_x0, ext_y1), 2.69, wt_ext, is_ext=True, phase=ph_ext, option=opt_garden, task=t_roof)
    add_wall(
        "W_EXT_WEST", l0, (ext_x0, ext_y1), (ext_x0, ext_y0), 2.80, wt_ext, is_ext=True,
        top_profile=west_profile, phase=ph_ext, option=opt_garden, task=t_roof,
    )
    add_opening("DOOR_GARDEN", "D12", wg_ext_s, OpeningKind.DOOR, 0.80, 0.05, 1.00, 2.10, "oakridge:door-front",
                swing=Swing.RIGHT_IN, open_angle=0.0, panel_style=PanelStyle.FULL_GLAZED, glazing_ratio=0.75,
                phase=ph_ext, option=opt_garden)
    add_opening("WIN_GARDEN_N", "W18", wg_ext_n, OpeningKind.WINDOW, 0.90, 0.85, 1.80, 1.40, "oakridge:win-std",
                mullions_x=2, mullions_y=1, phase=ph_ext, option=opt_garden)
    b.space("SP_GARDEN", l0, (14.60, 4.50), "Garden Studio (20.5 °C)", use="office").phase_created(ph_ext).design_option(opt_garden)

    # Competing non-primary DesignOption: lightweight glazed conservatory screen
    b.curtain_wall(
        "CW_CONSERV_E", l0, (13.00, 8.20), (16.00, 8.20),
        height=2.60, u_spacing=1.00, v_spacing=1.30,
        mullion_width=0.06, mullion_depth=0.10, panel_thickness=0.028,
        mullion_material=m_frame, glass_material=m_glass,
    ).phase_created(ph_ext).design_option(opt_conserv)

    # ------------------------------------------------------------------ Repeated AssemblyInstances (Patio Pergola)
    # Posts use Column templates; header beam and rafters use closed timber Shape templates
    # so the primary building frame solver in bim-struct stays strictly stable.
    def timber_box_shape(sid: str, x0: float, y0: float, z0: float, x1: float, y1: float, z1: float, level):
        verts = [
            (x0, y0, z0), (x1, y0, z0), (x1, y1, z0), (x0, y1, z0),
            (x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1),
        ]
        faces = [
            [[0, 3, 2, 1]],  # -Z
            [[4, 5, 6, 7]],  # +Z
            [[0, 1, 5, 4]],  # -Y
            [[2, 3, 7, 6]],  # +Y
            [[0, 4, 7, 3]],  # -X
            [[1, 2, 6, 5]],  # +X
        ]
        edges = [
            (0, 1), (1, 2), (2, 3), (3, 0),
            (4, 5), (5, 6), (6, 7), (7, 4),
            (0, 4), (1, 5), (2, 6), (3, 7),
        ]
        return b.shape(
            sid, verts, faces, list(range(6)), edges,
            level=level, face_materials=[m_timber] * 6,
        )

    post_tpl = b.column(
        "PERG_POST_TPL", (0.0, 0.0), l0, l1,
        section_b=0.16, section_h=0.16, material=m_timber,
    )
    asm_perg = b.assembly_definition("ASM_PERGOLA_POST", "Patio Timber Pergola Post", [post_tpl])
    for idx, px in enumerate((1.20, 4.20, 7.20), start=1):
        b.assembly_instance(
            f"PERG_INST_{idx}", asm_perg, translation_mat4(px, 10.90, 0.0), level=l0,
        ).phase_created(ph_ext).wbs_task(t_fin)
    hdr_tpl = timber_box_shape("PERG_HEADER_TPL", 0.90, 10.82, 0.00, 7.50, 10.98, 0.22, l1)
    asm_hdr = b.assembly_definition("ASM_PERGOLA_HEADER", "Patio Timber Pergola Header", [hdr_tpl])
    b.assembly_instance(
        "PERG_HDR_INST", asm_hdr, translation_mat4(0.0, 0.0, 0.0), level=l1,
    ).phase_created(ph_ext).wbs_task(t_fin)
    raf_tpl = timber_box_shape("PERG_RAFTER_TPL", -0.04, 8.785, 0.22, 0.04, 11.20, 0.36, l1)
    asm_raf = b.assembly_definition("ASM_PERGOLA_RAFTER", "Patio Timber Pergola Rafter", [raf_tpl])
    for idx, rx in enumerate((1.20, 2.40, 3.60, 4.80, 6.00, 7.20), start=1):
        b.assembly_instance(
            f"PERG_RAF_INST_{idx}", asm_raf, translation_mat4(rx, 0.0, 0.0), level=l1,
        ).phase_created(ph_ext).wbs_task(t_fin)

    # ------------------------------------------------------------------ Single Straight Stair & Railing
    # 17 risers * 0.17647 m = 3.0 m, tread 0.285 m -> Blondel = 0.638 m in [0.60, 0.65].
    # Spanning L0 -> L1 continuously ensures HostInterfaceGraph auto-voids carve the full stairwell.
    stair = b.stair("STAIR_MAIN", l0, l1, structure=StairStructure.WAIST_SLAB, waist_thickness=0.18, material=m_timber)
    b.stair_flight("STAIR_F1", stair, (4.85, 1.50), math.pi / 2.0, width=1.05, riser_count=17, tread=0.285, z=0.0)
    b.railing("RAIL_STAIR", 1.00, stair=stair, side=RailingSide.RIGHT, post_spacing=1.10, rail_radius=0.025, material=m_timber)
    b.railing("RAIL_LANDING", 1.00, level=l1, path=[(5.48, 1.40, 0.0), (5.48, 6.45, 0.0)], post_spacing=1.10, rail_radius=0.025, material=m_timber)

    # ------------------------------------------------------------------ First Floor Walls & Attic Gables
    w1_south = add_wall("W_1_SOUTH", l1, (0.0, 0.0), (11.7, 0.0), 2.9, wt_ext, is_ext=True)
    w1_east = add_wall("W_1_EAST", l1, (11.7, 0.0), (11.7, 8.6), 2.9, wt_ext, is_ext=True)
    w1_north = add_wall("W_1_NORTH", l1, (11.7, 8.6), (0.0, 8.6), 2.9, wt_ext, is_ext=True)
    w1_west = add_wall("W_1_WEST", l1, (0.0, 8.6), (0.0, 0.0), 2.9, wt_ext, is_ext=True)
    # Gable infill walls clipped cleanly to ROOF_MAIN via top_attach
    add_wall("W_GABLE_EAST", l2, (11.7, 0.0), (11.7, 8.6), 3.2, wt_ext, is_ext=True, top_attach=[roof_main], task=t_roof)
    add_wall("W_GABLE_WEST", l2, (0.0, 8.6), (0.0, 0.0), 3.2, wt_ext, is_ext=True, top_attach=[roof_main], task=t_roof)
    w1_land_w = add_wall("W_1_LAND_W", l1, (4.2, 0.0), (4.2, 8.6), 2.70, wt_int)
    w1_land_e = add_wall("W_1_LAND_E", l1, (7.1, 0.0), (7.1, 8.6), 2.70, wt_int)
    w1_bed1_n = add_wall("W_1_BED1_N", l1, (0.0, 5.8), (4.2, 5.8), 2.70, wt_int)
    add_wall("W_1_BED3_N", l1, (7.1, 3.2), (11.7, 3.2), 2.70, wt_int)
    add_wall("W_1_BATH_N", l1, (7.1, 5.0), (11.7, 5.0), 2.70, wt_int)

    # First-Floor Spaces (SP_LANDING has clear >= 1.50 m turning circle east of stair!)
    b.space("SP_BED1", l1, (2.4, 2.9), "Bedroom 1 (Master)", use="bedroom")
    b.space("SP_ENSUITE", l1, (2.1, 7.2), "En-Suite", use="bathroom")
    b.space("SP_LANDING", l1, (6.25, 4.3), "Landing", use="corridor")
    b.space("SP_BED2", l1, (9.4, 6.8), "Bedroom 2", use="bedroom")
    b.space("SP_BATH", l1, (9.4, 4.1), "Family Bathroom", use="bathroom")
    b.space("SP_BED3", l1, (9.4, 1.6), "Bedroom 3", use="bedroom")

    # First-Floor Openings
    add_opening("WIN_BED1_S", "W08", w1_south, OpeningKind.WINDOW, 1.00, 0.85, 2.20, 1.40, "oakridge:win-picture", mullions_x=2, mullions_y=1)
    add_opening("WIN_LAND_S", "W09", w1_south, OpeningKind.WINDOW, 4.95, 0.85, 1.40, 1.40, "oakridge:win-std", mullions_x=1, mullions_y=1)
    add_opening("WIN_BED3_S", "W10", w1_south, OpeningKind.WINDOW, 8.70, 0.85, 1.80, 1.40, "oakridge:win-std", mullions_x=2, mullions_y=1)
    add_opening("WIN_BED1_W", "W11", w1_west, OpeningKind.WINDOW, 5.20, 0.85, 1.60, 1.40, "oakridge:win-std", mullions_x=1, mullions_y=1)
    add_opening("WIN_ENSUITE_N", "W12", w1_north, OpeningKind.WINDOW, 9.00, 1.15, 1.20, 1.10, "oakridge:win-bath", mullions_x=1, mullions_y=0)
    add_opening("WIN_LAND_N", "W13", w1_north, OpeningKind.WINDOW, 5.45, 0.85, 1.20, 1.40, "oakridge:win-std", mullions_x=1, mullions_y=1)
    add_opening("WIN_BED2_N", "W14", w1_north, OpeningKind.WINDOW, 1.40, 0.85, 2.00, 1.40, "oakridge:win-picture", mullions_x=2, mullions_y=1)
    add_opening("WIN_BED2_E", "W15", w1_east, OpeningKind.WINDOW, 6.10, 0.85, 1.40, 1.40, "oakridge:win-std", mullions_x=1, mullions_y=1)
    add_opening("WIN_BATH_E", "W16", w1_east, OpeningKind.WINDOW, 3.65, 1.15, 0.90, 1.10, "oakridge:win-bath", mullions_x=1, mullions_y=0)
    add_opening("WIN_BED3_E", "W17", w1_east, OpeningKind.WINDOW, 0.90, 0.85, 1.40, 1.40, "oakridge:win-std", mullions_x=1, mullions_y=1)
    add_opening("DOOR_BED1", "D07", w1_land_w, OpeningKind.DOOR, 0.45, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.LEFT_IN, open_angle=0.25, panel_style=PanelStyle.SOLID, glazing_ratio=0.0)
    add_opening("DOOR_ENSUITE", "D08", w1_bed1_n, OpeningKind.DOOR, 2.50, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.RIGHT_IN, open_angle=0.20, panel_style=PanelStyle.SOLID, glazing_ratio=0.0)
    add_opening("DOOR_BED3", "D09", w1_land_e, OpeningKind.DOOR, 1.15, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.LEFT_IN, open_angle=0.25, panel_style=PanelStyle.SOLID, glazing_ratio=0.0)
    add_opening("DOOR_BATH", "D10", w1_land_e, OpeningKind.DOOR, 3.65, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.RIGHT_IN, open_angle=0.20, panel_style=PanelStyle.SOLID, glazing_ratio=0.0)
    add_opening("DOOR_BED2", "D11", w1_land_e, OpeningKind.DOOR, 6.70, 0.00, 0.90, 2.10, "oakridge:door-internal",
                swing=Swing.LEFT_IN, open_angle=0.25, panel_style=PanelStyle.SOLID, glazing_ratio=0.0)

    # ------------------------------------------------------------------ Structural Frame & Masonry Chimney
    col_pw = b.column("COL_PORCH_W", (4.00, -1.35), l0, l1, 0.20, 0.20, m_steel).phase_created(ph_existing).wbs_task(t_frame)
    col_pe = b.column("COL_PORCH_E", (6.40, -1.35), l0, l1, 0.20, 0.20, m_steel).phase_created(ph_existing).wbs_task(t_frame)
    b.foundation("FND_PORCH_W", FoundationKind.PAD, col_pw, 0.70, 0.25, 0.25, material=m_concrete).phase_created(ph_existing).wbs_task(t_sub)
    b.foundation("FND_PORCH_E", FoundationKind.PAD, col_pe, 0.70, 0.25, 0.25, material=m_concrete).phase_created(ph_existing).wbs_task(t_sub)

    # Interior structural column supporting SLAB_FIRST (exercises slab plate FEM & punching shear).
    col_kitch = b.column("COL_KITCH_PIER", (8.90, 3.15), l0, l1, 0.22, 0.22, m_steel).phase_created(ph_existing).wbs_task(t_frame)
    b.foundation("FND_KITCH_PIER", FoundationKind.PAD, col_kitch, 0.75, 0.35, 0.25, material=m_concrete).phase_created(ph_existing).wbs_task(t_sub)

    beam_porch = b.beam(
        "BEAM_PORCH", l1, (4.10, -1.35), (6.30, -1.35), 0.20, 0.24, m_steel, z_offset=0.0,
    ).phase_created(ph_existing).wbs_task(t_frame)

    b.chimney(
        "CHIMNEY_MAIN", l0, (ch_x, ch_y), ch_w, ch_d, m_chimney,
        height=10.30, coping_overhang=0.06, flue_count=2, flashing=True, coping_material=m_stone,
    ).phase_created(ph_existing).wbs_task(t_roof)

    b.support("SUP_PORCH_W", (4.00, -1.35, 0.0), (True, True, True), (True, True, True))
    b.support("SUP_PORCH_E", (6.40, -1.35, 0.0), (True, True, True), (True, True, True))
    b.support("SUP_KITCH_PIER", (8.90, 3.15, 0.0), (True, True, True), (True, True, True))
    b.line_load("LOAD_PORCH_LINE", (0.0, 0.0, -4000.0), "dead", host=beam_porch)
    b.area_load("LOAD_FIRST_AREA", slab_1, 2000.0, "live")
    b.load_combination("COMB_ULS", "ULS_1", ["dead", "live"], [1.35, 1.50])

    # ------------------------------------------------------------------ Furniture, Sanitaryware & Services
    def add_furn(fid: str, level, x: float, y: float, angle: float, product: str, z_offset: float | None = None):
        return b.furniture(fid, level, (x, y), angle, product, z_offset=z_offset).phase_created(ph_existing).wbs_task(t_fin)

    # Living Room
    add_furn("F_SOFA", l0, 1.55, 4.30, math.pi / 2.0, "oakridge:sofa-3")
    add_furn("F_ARMCHAIR", l0, 2.75, 2.35, 0.30, "oakridge:armchair-1")
    add_furn("F_COFFEE", l0, 2.65, 4.30, math.pi / 2.0, "oakridge:table-coffee")
    add_furn("F_RAD_LIVING", l0, 2.10, 0.30, 0.0, "oakridge:rad-panel", z_offset=0.15)
    add_furn("F_LUM_LIVING", l0, 2.10, 4.30, 0.0, "oakridge:lum-pendant", z_offset=2.35)
    # Study
    add_furn("F_DESK", l0, 10.40, 0.90, 0.0, "oakridge:desk-study")
    add_furn("F_CHAIR_STDY", l0, 10.40, 1.55, math.pi, "oakridge:chair-dining")
    # Ground WC
    add_furn("F_WC_G", l0, 8.10, 0.65, 0.0, "oakridge:wc-std")
    add_furn("F_BASIN_G", l0, 8.65, 1.60, -math.pi / 2.0, "oakridge:basin-std")
    # Kitchen / Dining
    add_furn("F_KITCH_BASE", l0, 11.10, 5.60, math.pi / 2.0, "oakridge:kitchen-base")
    add_furn("F_KITCH_WALL", l0, 11.25, 5.60, math.pi / 2.0, "oakridge:kitchen-wall", z_offset=1.45)
    add_furn("F_DINING_TBL", l0, 8.90, 6.20, 0.0, "oakridge:table-dining")
    add_furn("F_CHAIR_D1", l0, 8.40, 5.40, 0.0, "oakridge:chair-dining")
    add_furn("F_CHAIR_D2", l0, 9.40, 5.40, 0.0, "oakridge:chair-dining")
    add_furn("F_CHAIR_D3", l0, 8.40, 7.00, math.pi, "oakridge:chair-dining")
    add_furn("F_CHAIR_D4", l0, 9.40, 7.00, math.pi, "oakridge:chair-dining")
    add_furn("F_LUM_KITCH", l0, 8.90, 6.20, 0.0, "oakridge:lum-pendant", z_offset=2.35)
    # Bedroom 1 (Master)
    add_furn("F_BED1", l1, 2.05, 2.80, math.pi / 2.0, "oakridge:bed-king")
    add_furn("F_WARD_1", l1, 2.10, 5.30, math.pi, "oakridge:wardrobe-150")
    add_furn("F_RAD_BED1", l1, 2.10, 0.30, 0.0, "oakridge:rad-panel", z_offset=0.15)
    # En-Suite
    add_furn("F_SHOWER_ES", l1, 0.80, 7.80, 0.0, "oakridge:shower-90")
    add_furn("F_WC_ES", l1, 2.20, 7.95, math.pi, "oakridge:wc-std")
    add_furn("F_BASIN_ES", l1, 3.30, 7.95, math.pi, "oakridge:basin-std")
    # Family Bathroom
    add_furn("F_BATH_1", l1, 10.45, 4.10, 0.0, "oakridge:bath-170")
    add_furn("F_WC_1", l1, 8.30, 4.55, math.pi, "oakridge:wc-std")
    add_furn("F_BASIN_1", l1, 9.20, 4.55, math.pi, "oakridge:basin-std")
    # Bedroom 2 & Bedroom 3
    add_furn("F_BED2", l1, 9.60, 6.90, -math.pi / 2.0, "oakridge:bed-double")
    add_furn("F_WARD_2", l1, 8.10, 5.50, 0.0, "oakridge:wardrobe-150")
    add_furn("F_BED3", l1, 9.60, 1.55, -math.pi / 2.0, "oakridge:bed-single")

    # ------------------------------------------------------------------ MEP Systems & Ports
    # Routed together via `bim route --all`. Gravity drainage outlet sits at z=0.08 below WC z=0.30
    # so every synthesized foul drainage run flows strictly downhill (>= 0.0125 slope).
    sys_cw = b.mep_system("MEP_CW", "Cold Water Supply", MepService.COLD_WATER, MepMedium.WATER, density=998.0, viscosity=0.001)
    b.port("P_CW_SRC", sys_cw, PortKind.SOURCE, at=(7.80, 2.25, 0.35), pressure=300000.0)
    b.port("P_CW_WC", sys_cw, PortKind.SINK, at=(8.10, 1.05, 0.35), flow=0.00012)
    b.port("P_CW_KITCH", sys_cw, PortKind.SINK, at=(10.65, 5.60, 0.55), flow=0.00020)

    sys_hw = b.mep_system("MEP_HW", "Hot Water Supply", MepService.HOT_WATER, MepMedium.WATER, density=983.0, viscosity=0.00047)
    b.port("P_HW_SRC", sys_hw, PortKind.SOURCE, at=(10.20, 2.85, 0.50), pressure=280000.0)
    b.port("P_HW_KITCH", sys_hw, PortKind.SINK, at=(10.65, 5.85, 0.55), flow=0.00018)

    sys_dr = b.mep_system("MEP_DRAIN", "Foul Drainage", MepService.DRAINAGE, MepMedium.WATER, density=1000.0, viscosity=0.0012)
    b.port("P_DR_OUT", sys_dr, PortKind.SOURCE, at=(8.10, 2.25, 0.08), pressure=101325.0)
    b.port("P_DR_WC", sys_dr, PortKind.SINK, at=(8.10, 1.15, 0.30), flow=0.00080)

    sys_hvac = b.mep_system("MEP_HVAC", "MVHR Supply Air", MepService.SUPPLY_AIR, MepMedium.AIR, density=1.2, viscosity=1.81e-5)
    b.port("P_HVAC_AHU", sys_hvac, PortKind.SOURCE, at=(6.40, 2.00, 2.55), pressure=150.0)
    b.port("P_HVAC_LIV", sys_hvac, PortKind.SINK, at=(2.10, 2.00, 2.55), flow=0.035)

    sys_el = b.mep_system("MEP_ELEC", "Ground Lighting & Power", MepService.ELECTRICAL, MepMedium.ELECTRICITY)
    b.port("P_EL_PANEL", sys_el, PortKind.SOURCE, at=(7.55, 1.85, 1.50))
    p_el_liv = b.port("P_EL_LIV", sys_el, PortKind.SINK, at=(2.10, 4.30, 2.68))
    p_el_kitch = b.port("P_EL_KITCH", sys_el, PortKind.SINK, at=(7.70, 6.20, 2.68))
    pb_g = b.panelboard(
        "PB_GROUND", sys_el, l0, (7.55, 1.85, 1.50),
        voltage=230.0, max_amps=100.0, demand_factor=0.8, phases=1, circuit_breaker_amps=16.0,
    ).phase_created(ph_existing).wbs_task(t_mep)
    b.circuit(
        "CIRC_GROUND", pb_g, 230.0,
        loads=[p_el_liv, p_el_kitch],
        load_watts=[450.0, 1200.0],
        conductor_area=2.5e-6, resistivity=1.68e-8, length=18.0,
    )

    # ------------------------------------------------------------------ Annotations, SectionMarker & DetailMarker
    b.section_marker(
        "SEC_AA", "A", (-4.8, 4.3), (17.8, 4.3),
        direction=SectionDir.LEFT, sheet_ref="A201", view="plan:L0_GROUND@1.2",
    )
    b.detail_marker(
        "DET_D1", "D1", "plan:L0_GROUND@1.2", (3.6, -1.8), 3.4, 3.2,
        scale=25.0, sheet_ref="A301",
    )

    pt_sw = b.point("PT_SW", 0.0, 0.0, z=0.0)
    pt_sb = b.point("PT_SB", 4.2, 0.0, z=0.0)
    pt_sc = b.point("PT_SC", 7.1, 0.0, z=0.0)
    pt_se = b.point("PT_SE", 11.7, 0.0, z=0.0)
    pt_nw = b.point("PT_NW", 0.0, 8.6, z=0.0)
    b.dimension("DIM_SOUTH_CHAIN", "plan:L0_GROUND@1.2", a=pt_sw, b=pt_se, offset=-1.2, chain=[pt_sw, pt_sb, pt_sc, pt_se])
    b.dimension("DIM_WEST_OVERALL", "plan:L0_GROUND@1.2", a=pt_sw, b=pt_nw, offset=1.2)

    return b


def main() -> None:
    bim = find_bim()

    for fname in ("bim.sqlite", "bim.sqlite-wal", "bim.sqlite-shm", "doc.oplog"):
        p = HERE / fname
        if p.exists():
            p.unlink()

    run_bim(bim, ["init", str(HERE)])

    cat_path = HERE / "catalogs" / "oakridge" / "catalog.json"
    cat = json.loads(cat_path.read_text(encoding="utf-8"))
    for prod in cat["products"]:
        run_bim(bim, ["catalog", "use", str(HERE), f"oakridge:{prod['sku']}"])

    builder = build_model()
    builder.build_into(HERE, bim_bin=bim, init=False)

    # Coordinated multi-system MEP routing across all 5 networks using wet-core chase.
    run_bim(bim, ["route", str(HERE), "--all", "--chase", "8.10,2.00", "--json"])

    run_bim(bim, ["commit", str(HERE), "-m", "Oakridge House schema-4 golden model (bim-sdk)"])
    print(f"Built Oakridge House schema-4 in {HERE} via bim-sdk ({len(cat['products'])} catalog products)")


if __name__ == "__main__":
    main()
