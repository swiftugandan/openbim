#!/usr/bin/env python3
"""Reproducible bim-sdk generator for Oakridge Campus (OpenBIM schema 4 federated model).

Federates `../oakridge-house` via a confined `ModelLink` (run commands with `--link-root examples`),
and adds a Campus Mobility Pavilion featuring repeated AssemblyInstances, curved arc landscape
wall, sloped apron slab, barrel-vault roof, GradingPad earthworks, 3-phase electrical distribution,
multi-phase lifecycle, competing DesignOptions, constraints, and 4D schedule tasks.

Usage:
  python3 examples/oakridge-campus/build.py
"""
from __future__ import annotations

import math
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent

SDK_DIR = REPO / "crates" / "bim-sdk" / "python"
if str(SDK_DIR) not in sys.path:
    sys.path.insert(0, str(SDK_DIR))

from bim_sdk import (  # noqa: E402
    ConstraintKind,
    DisplayUnits,
    FoundationKind,
    GridBubbles,
    HatchPattern,
    LayerRole,
    MepMedium,
    MepService,
    OpeningKind,
    PanelStyle,
    PortKind,
    ProjectBuilder,
    RoofFraming,
    SectionDir,
    Swing,
    Texture,
    identity_mat4,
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

    opt_vault = b.design_option("OPT_PAV_VAULT", "Barrel Vault Pavilion", "PavilionRoof", is_primary=True)
    opt_canopy = b.design_option("OPT_PAV_FLAT", "Alternate Timber Canopy", "PavilionRoof", is_primary=False)

    # ------------------------------------------------------------------ 4D Schedule Tasks
    t_site = b.schedule_task("T_SITE", "1.0", "Campus Grading & Services", 0.0, 14.0)
    t_pav = b.schedule_task("T_PAV", "2.0", "Pavilion Structure & Vault", 14.0, 22.0, predecessors=[t_site])
    t_elec = b.schedule_task("T_ELEC", "3.0", "3-Phase Feeder & EV Bay", 26.0, 10.0, predecessors=[t_site])
    t_hand = b.schedule_task("T_HAND", "4.0", "Landscaping & Commissioning", 36.0, 8.0, predecessors=[t_pav, t_elec])

    # ------------------------------------------------------------------ Materials
    m_grass = b.material(
        "MAT_CAMPUS_GRASS", "Campus parkland turf",
        join_priority=100, base_color="#5c8244", roughness=0.94,
        texture=Texture.GRASS, texture_scale=3.0, hatch_pattern=HatchPattern.SOLID,
        embodied_carbon=0.0, cost_rate=10.0,
    )
    m_conc = b.material(
        "MAT_CAMPUS_CONC", "C35/45 campus concrete",
        density=2400.0, conductivity=1.65, E=32e9, G=13e9, fy=35e6, fc=35e6,
        bearing_capacity=180000.0, join_priority=600,
        base_color="#8e9499", roughness=0.84,
        texture=Texture.CONCRETE, texture_scale=2.0, hatch_pattern=HatchPattern.CONCRETE,
        embodied_carbon=0.14, cost_rate=190.0,
    )
    m_brick = b.material(
        "MAT_CAMPUS_BRICK", "Kiln-fired buff brick",
        density=1900.0, conductivity=0.77, fc=12e6, join_priority=750,
        base_color="#b38764", roughness=0.86,
        texture=Texture.BRICK, texture_scale=0.85, hatch_pattern=HatchPattern.BRICK,
        acoustic_rw=46.0, solar_absorptance=0.58, embodied_carbon=0.22, cost_rate=245.0,
    )
    m_insul = b.material(
        "MAT_CAMPUS_INSUL", "Wood-fibre insulation",
        density=110.0, conductivity=0.038, join_priority=700,
        base_color="#d9be7a", roughness=0.92,
        hatch_pattern=HatchPattern.INSULATION, embodied_carbon=0.09, cost_rate=120.0,
    )
    m_timber = b.material(
        "MAT_CAMPUS_GLULAM", "Glulam GL28h timber",
        density=500.0, conductivity=0.13, E=12.6e9, G=7.8e8, fy=28e6, fc=28e6,
        join_priority=800, base_color="#9c6c42", roughness=0.55,
        texture=Texture.WOOD, texture_scale=1.2, hatch_pattern=HatchPattern.WOOD,
        embodied_carbon=0.20, cost_rate=620.0,
    )
    m_zinc = b.material(
        "MAT_CAMPUS_ZINC", "Pre-weathered zinc standing-seam warm roof",
        density=7100.0, conductivity=0.025, join_priority=750,
        base_color="#5f6f7f", roughness=0.40, metallic=0.70,
        hatch_pattern=HatchPattern.STEEL, solar_absorptance=0.50,
        embodied_carbon=1.90, cost_rate=440.0,
    )
    m_steel = b.material(
        "MAT_CAMPUS_STEEL", "Galvanised S355 steel",
        density=7850.0, conductivity=50.0, E=210e9, G=81e9, fy=355e6,
        join_priority=800, base_color="#4c5a69", roughness=0.35, metallic=0.82,
        hatch_pattern=HatchPattern.STEEL, embodied_carbon=1.55, cost_rate=2300.0,
    )
    m_glass = b.material(
        "MAT_CAMPUS_GLASS", "Solar-control double glazing",
        density=2500.0, conductivity=1.1,
        base_color="#bddbe8", roughness=0.08, transmission=0.76,
        hatch_pattern=HatchPattern.GLASS, shgc=0.42, embodied_carbon=0.85, cost_rate=650.0,
    )

    # ------------------------------------------------------------------ Site & GradingPad
    site = b.site(
        "SITE_CAMPUS",
        name="Oakridge Campus — North Meadow",
        ground_elevation=-0.30,
        true_north_angle=0.2618,
        display_units=DisplayUnits.MM,
        crs="EPSG:27700",
        survey_point=[530210.0, 180420.0, 14.5],
        project_base_point=[0.0, 0.0, 0.0, 0.2618],
        latitude=51.5074,
        longitude=-0.1278,
        earth_depth=1.8,
        terrain_vertices=[
            (23.2, -12.0, -0.36),
            (42.0, -12.0, -0.36),
            (42.0, 22.0, -0.32),
            (23.2, 22.0, -0.32),
        ],
        terrain_triangles=[(0, 1, 2), (0, 2, 3)],
        material=m_grass,
    )
    b.grading_pad(
        "GP_PAVILION",
        site=site,
        elevation=-0.32,
        boundary=rect_boundary(23.4, -1.5, 34.0, 8.5),
        batter_slope=2.5,
    ).phase_created(ph_existing).wbs_task(t_site)

    # ------------------------------------------------------------------ Federated ModelLink
    # Confined relative link resolved with `--link-root examples` (no `..` traversal).
    b.model_link(
        "LINK_HOUSE",
        path="oakridge-house",
        discipline="arch",
        transform=identity_mat4(),
        active=True,
    ).phase_created(ph_existing)

    # ------------------------------------------------------------------ Levels & Grids
    l0 = b.level("CL0_GROUND", 0.0, name="Campus Ground")
    l1 = b.level("CL1_EAVES", 3.10, name="Pavilion Eaves")

    gc1 = b.grid("CGRID_E", "E", (24.0, -2.0), (24.0, 8.5), bubbles=GridBubbles.BOTH)
    gc2 = b.grid("CGRID_F", "F", (31.5, -2.0), (31.5, 8.5), bubbles=GridBubbles.BOTH)
    b.grid("CGRID_G1", "10", (22.5, 0.0), (33.5, 0.0), bubbles=GridBubbles.BOTH)
    b.grid("CGRID_G2", "11", (22.5, 6.0), (33.5, 6.0), bubbles=GridBubbles.BOTH)

    # ------------------------------------------------------------------ WallType
    wt_pav = (
        b.wall_type("WT_PAV_EXT")
        .layer(0.10, m_conc, LayerRole.CORE)
        .layer(0.16, m_insul, LayerRole.INSULATION)
        .layer(0.10, m_brick, LayerRole.CLADDING)
    )

    # ------------------------------------------------------------------ Campus Mobility Pavilion
    # Positioned at x in [24.0, 31.5], y in [0.0, 6.0] — cleanly separated from oakridge-house.
    b.slab(
        "SLAB_PAV_FLOOR", l0, rect_boundary(24.0, 0.0, 31.5, 6.0), 0.25,
        slope=0.02, slope_angle=0.0, material=m_conc,
    ).phase_created(ph_ext).design_option(opt_vault).wbs_task(t_pav)

    w_ps = b.wall("W_PAV_S", l0, (24.0, 0.0), (31.5, 0.0), 3.10, wt_pav, grid_a=gc1).phase_created(ph_ext).design_option(opt_vault).wbs_task(t_pav)
    b.wall("W_PAV_ARC_E", l0, (31.5, 0.0), (31.5, 6.0), 3.10, wt_pav, arc_bulge=0.65, grid_a=gc2).phase_created(ph_ext).design_option(opt_vault).wbs_task(t_pav)
    w_pn = b.wall("W_PAV_N", l0, (31.5, 6.0), (24.0, 6.0), 3.10, wt_pav).phase_created(ph_ext).design_option(opt_vault).wbs_task(t_pav)
    b.wall("W_PAV_W", l0, (24.0, 6.0), (24.0, 0.0), 3.10, wt_pav, grid_a=gc1).phase_created(ph_ext).design_option(opt_vault).wbs_task(t_pav)

    b.opening(
        "D_PAV_MAIN", w_ps, OpeningKind.DOOR, 1.80, 0.0, 1.80, 2.20,
        tag="PD01", swing=Swing.DOUBLE, panel_style=PanelStyle.FULL_GLAZED,
        glazing_ratio=0.75, frame_material=m_steel, glass_material=m_glass, leaf_material=m_timber,
    ).phase_created(ph_ext).design_option(opt_vault)
    b.opening(
        "W_PAV_NORTH", w_pn, OpeningKind.WINDOW, 2.00, 0.90, 2.40, 1.40,
        tag="PW01", mullions_x=2, mullions_y=1, frame_material=m_steel, glass_material=m_glass,
    ).phase_created(ph_ext).design_option(opt_vault)

    b.foundation("FND_PAV_S", FoundationKind.STRIP, w_ps, 0.55, 0.30, 0.30, material=m_conc).phase_created(ph_ext).wbs_task(t_site)
    b.foundation("FND_PAV_N", FoundationKind.STRIP, w_pn, 0.55, 0.30, 0.30, material=m_conc).phase_created(ph_ext).wbs_task(t_site)

    b.space("SP_PAVILION", l0, (27.75, 3.00), "Mobility Pavilion (18.0 °C)", use="office").phase_created(ph_ext).design_option(opt_vault)

    roof_pav = b.roof(
        "ROOF_PAVILION", l1,
        material=m_zinc, fascia_depth=0.0, soffit_width=0.0, bargeboard_depth=0.0,
        gutter=False, ridge_cap=False, downpipe=False,
        framing=RoofFraming.NONE,
    ).phase_created(ph_ext).design_option(opt_vault).wbs_task(t_pav)
    b.roof_plane(
        "RP_PAV_VAULT", roof_pav,
        boundary=rect_boundary(23.7, -0.3, 31.8, 6.3),
        slope=0.16, angle=0.0, thickness=0.20,
        eave_elevation=0.05, vault_radius=5.2,
    ).phase_created(ph_ext).design_option(opt_vault).wbs_task(t_pav)

    # Alternate non-primary DesignOption: lightweight timber flat canopy
    b.slab(
        "SLAB_PAV_ALT_CANOPY", l1, rect_boundary(24.0, 0.0, 31.5, 6.0), 0.18,
        material=m_timber,
    ).phase_created(ph_ext).design_option(opt_canopy).wbs_task(t_pav)

    # Live campus constraints
    b.constraint("CC_PAV_PAR", ConstraintKind.PARALLEL, w_ps, b=w_pn)
    b.constraint("CC_PAV_SPAN", ConstraintKind.DISTANCE, w_ps, b=w_pn, value=6.0)

    # Curved landscape seat wall south of campus walkway
    b.wall("W_LANDSCAPE_ARC", l0, (22.5, -3.2), (30.5, -3.2), 0.75, wt_pav, arc_bulge=-0.60).phase_created(ph_renov).wbs_task(t_hand)

    # ------------------------------------------------------------------ Repeated AssemblyInstances (Cycle Shelter Bays)
    shelter_post = b.column("SH_POST_TPL", (0.0, 0.0), l0, l1, 0.16, 0.16, m_steel)
    asm_bay = b.assembly_definition("ASM_SHELTER_POST", "Cycle Shelter Portal Post", [shelter_post])
    for idx, x in enumerate((25.0, 27.5, 30.0), start=1):
        b.assembly_instance(
            f"SHELTER_POST_{idx}", asm_bay, translation_mat4(x, 7.60, 0.0), level=l0,
        ).phase_created(ph_ext).wbs_task(t_hand)

    # ------------------------------------------------------------------ 3-Phase Electrical Distribution
    sys_el = b.mep_system("CMEP_ELEC", "Campus 3-Phase Feeder", MepService.ELECTRICAL, MepMedium.ELECTRICITY)
    b.port("CP_EL_SRC", sys_el, PortKind.SOURCE, at=(24.40, 0.45, 1.50))
    ev1 = b.port("CP_EV_1", sys_el, PortKind.SINK, at=(26.00, 5.40, 1.40))
    ev2 = b.port("CP_EV_2", sys_el, PortKind.SINK, at=(29.00, 5.40, 1.40))
    pb_3p = b.panelboard(
        "PB_CAMPUS_3P", sys_el, l0, (24.40, 0.45, 1.50),
        voltage=400.0, max_amps=125.0, demand_factor=0.85, phases=3, circuit_breaker_amps=63.0,
    ).phase_created(ph_ext).wbs_task(t_elec)
    b.circuit(
        "CIRC_EV_3P", pb_3p, 400.0,
        loads=[ev1, ev2],
        load_watts=[7400.0, 7400.0],
        conductor_area=10e-6, resistivity=1.68e-8, length=24.0,
    )

    # Structural column support & load
    b.area_load("LOAD_PAV_AREA", "SLAB_PAV_FLOOR", 2500.0, "live")
    b.load_combination("CCOMB_ULS", "ULS_CAMPUS", ["dead", "live"], [1.35, 1.50])

    # Campus section marker
    b.section_marker(
        "CSEC_AA", "B", (22.0, 3.0), (33.5, 3.0),
        direction=SectionDir.LEFT, sheet_ref="C101", view="plan:CL0_GROUND@1.2",
    )

    return b


def main() -> None:
    bim = find_bim()

    for fname in ("bim.sqlite", "bim.sqlite-wal", "bim.sqlite-shm", "doc.oplog"):
        p = HERE / fname
        if p.exists():
            p.unlink()

    run_bim(bim, ["init", str(HERE)])
    builder = build_model()
    builder.build_into(HERE, bim_bin=bim, init=False)

    # Route campus electrical feeder cleanly.
    run_bim(bim, ["route", str(HERE), "--all", "--json"])
    run_bim(bim, ["commit", str(HERE), "-m", "Oakridge Campus schema-4 federated golden model (bim-sdk)"])
    print(f"Built Oakridge Campus schema-4 in {HERE} via bim-sdk")


if __name__ == "__main__":
    main()
