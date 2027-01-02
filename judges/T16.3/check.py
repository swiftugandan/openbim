"""External-oracle judge for T16.3:
- Member gravity self-weight (`w = rho * A * g`, g = 9.81) in `dead` / `DL` cases for columns,
  beams, and standalone chimneys (and zero self-weight when density is omitted or 0).
- Top-of-column snapping for both face-connected and centerline beams with `z_offset = 0`:
  zero spurious `#2` column stub splits.
- Masonry wall multi-storey axial takedown (slab AreaLoad + RoofPlane minus RoofOpening + upper
  wall + self-weight), `layer_role: "core"` thickness & `Material.fc` slenderness reduction.
- Strip & pad foundation soil bearing pressure `q_max` (including fixed-base eccentric moment
  and default 150000 Pa bearing capacity) cross-checked against PyNite & closed forms.
- `bim validate` catches overstressed `wall_bearing_max` & `foundation_bearing_max` across
  `ibc`, `eurocode`, and `uk-regs`, and passes well-proportioned models.
- MCP `structural_utilization` returns sorted `members`, `lintels`, `walls`, and `foundations`.
"""
import json
import math
import os
import subprocess
import sys

from Pynite import FEModel3D

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "lib"))
import v2  # noqa: E402

G = 9.81


def rect_props(b, h):
    a, c = max(b, h), min(b, h)
    j = a * c**3 * (1.0 / 3.0 - 0.21 * (c / a) * (1.0 - c**4 / (12.0 * a**4)))
    return b * h, b * h**3 / 12.0, h * b**3 / 12.0, j


def mcp_call(mcp_bin, project_dir, requests):
    lines = [json.dumps({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "judge-t16-3", "version": "1.0"},
        },
    })]
    for idx, req in enumerate(requests, start=1):
        lines.append(json.dumps({"jsonrpc": "2.0", "id": idx, **req}))
    proc = subprocess.run(
        [mcp_bin, project_dir],
        input="\n".join(lines) + "\n",
        capture_output=True,
        text=True,
        timeout=60,
    )
    if proc.returncode != 0:
        v2.fail(f"bim-mcp exited {proc.returncode}: {proc.stderr.strip()[:400]}")
    out = {}
    for line in proc.stdout.splitlines():
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        if "id" in msg:
            out[msg["id"]] = msg
    return out


def pad_q_max(n_tot, mx, my, width):
    area = width * width
    if n_tot <= 0.0:
        return 0.0
    ex = abs(my) / n_tot
    ey = abs(mx) / n_tot
    if ex / width + ey / width <= 1.0 / 6.0:
        return (n_tot / area) * (1.0 + 6.0 * (ex + ey) / width)
    if ey <= 1e-9:
        return 2.0 * n_tot / (3.0 * width * max(width / 2.0 - ex, 0.01 * width))
    if ex <= 1e-9:
        return 2.0 * n_tot / (3.0 * width * max(width / 2.0 - ey, 0.01 * width))
    return (n_tot / area) * (1.0 + 6.0 * (ex + ey) / width)


def check_chimney_self_weight(bim):
    d = bim.project("t16_3_chimney")
    rho, w, dp, h, factor = 1900.0, 0.64, 0.96, 8.5, 1.35
    pad_w, pad_t, conc_rho, allow_pa = 1.20, 0.30, 2400.0, 150000.0
    ops = v2.ops_doc(
        v2.create("MAT_BRICK", "Material", {"name": "Brickwork", "density": rho, "fc": 8e6}),
        v2.create("MAT_CONC", "Material", {"name": "Concrete", "density": conc_rho}),  # default 150 kPa
        v2.create("MAT_ZERO", "Material", {"name": "Weightless", "fc": 8e6}),
        v2.create("L0", "Level", {"elevation": 0.0}),
        v2.create("L3", "Level", {"elevation": h}),
        v2.create("CH1", "Chimney", {
            "level": v2.ref("L0"), "top": v2.ref("L3"),
            "x": 0.0, "y": 0.0, "width": w, "depth": dp,
            "material": v2.ref("MAT_BRICK"),
        }),
        v2.create("CH_ZERO", "Chimney", {
            "level": v2.ref("L0"), "height": 4.0,
            "x": 5.0, "y": 0.0, "width": 0.5, "depth": 0.5,
            "material": v2.ref("MAT_ZERO"),
        }),
        v2.create("FND_CH1", "Foundation", {
            "kind": "pad", "host": v2.ref("CH1"),
            "width": pad_w, "depth": 0.30, "thickness": pad_t,
            "material": v2.ref("MAT_CONC"),
        }),
        v2.create("LC_DEAD", "LoadCombination", {"name": "ULS_DEAD", "cases": ["dead"], "factors": [factor]}),
    )
    bim.apply(d, ops, "chimney.json")
    res = bim.json(["solve", d, "--trade", "struct"])

    # PyNite oracle (y-up): vertical chimney from (0,0,0) to (0,h,0) with axial self-weight
    m = FEModel3D()
    m.add_node("N0", 0.0, 0.0, 0.0)
    m.add_node("N1", 0.0, h, 0.0)
    a, iy, iz, j = rect_props(w, dp)
    m.add_material("Brick", 10e9, 10e9 / 2.4, 0.2, rho)
    m.add_section("Sec", a, iy, iz, j)
    m.add_member("CH1", "N0", "N1", "Brick", "Sec")
    m.def_support("N0", True, True, True, True, True, True)
    m.add_member_dist_load("CH1", "FY", -rho * a * G, -rho * a * G, 0.0, h, "dead")
    m.add_load_combo("ULS_DEAD", {"dead": factor})
    m.analyze_linear()
    want_rz = float(m.nodes["N0"].RxnFY["ULS_DEAD"])

    nodes = {n["id"]: (n["x"], n["y"], n["z"]) for n in res["nodes"]}
    ch1_reac = [r for r in res["reactions"] if abs(nodes[r["node"]][0]) < 1e-6]
    ch0_reac = [r for r in res["reactions"] if abs(nodes[r["node"]][0] - 5.0) < 1e-6]
    if len(ch1_reac) != 1 or len(ch0_reac) != 1:
        v2.fail(f"expected 1 reaction each for CH1 and CH_ZERO, got {res['reactions']}")
    v2.close(ch1_reac[0]["fz"], want_rz, 1e-4, "CH1 self-weight reaction fz")
    v2.close(ch0_reac[0]["fz"], 0.0, 1e-6, "CH_ZERO zero-density reaction fz", abs_tol=1e-6)

    fnds = {f["id"]: f for f in res["foundations"]}
    if "FND_CH1" not in fnds:
        v2.fail(f"FND_CH1 missing from foundations[]: {res['foundations']}")
    want_q = want_rz / (pad_w * pad_w) + factor * conc_rho * pad_t * G
    v2.close(fnds["FND_CH1"]["allowable_pa"], allow_pa, 1e-9, "FND_CH1 default allowable_pa")
    v2.close(fnds["FND_CH1"]["bearing_pressure_pa"], want_q, 1e-4, "FND_CH1 bearing_pressure_pa")
    v2.close(fnds["FND_CH1"]["utilization"], want_q / allow_pa, 1e-4, "FND_CH1 utilization")
    if fnds["FND_CH1"]["host"] != "CH1":
        v2.fail(f"FND_CH1 host expected 'CH1', got {fnds['FND_CH1']['host']!r}")


def check_portal_top_snap_and_pynite(bim, beam_x1, beam_x2, case_name, label):
    d = bim.project(f"t16_3_portal_{label}")
    e_mod, g_mod, fy, rho = 210e9, 81e9, 275e6, 7850.0
    col_b, col_h, col_len = 0.20, 0.20, 3.0
    bm_b, bm_h, span = 0.20, 0.24, 2.40
    udl = -4000.0
    pad_w, pad_t, conc_rho, allow_pa = 0.70, 0.25, 2400.0, 120000.0
    factor = 1.35

    ops = v2.ops_doc(
        v2.create("MAT_STEEL", "Material", {"name": "Steel", "E": e_mod, "G": g_mod, "fy": fy, "density": rho}),
        v2.create("MAT_CONC", "Material", {"name": "Concrete", "density": conc_rho, "bearing_capacity": allow_pa}),
        v2.create("L0", "Level", {"elevation": 0.0}),
        v2.create("L1", "Level", {"elevation": col_len}),
        v2.create("CW", "Column", {
            "x": 0.0, "y": 0.0, "base": v2.ref("L0"), "top": v2.ref("L1"),
            "section_b": col_b, "section_h": col_h, "material": v2.ref("MAT_STEEL"),
        }),
        v2.create("CE", "Column", {
            "x": span, "y": 0.0, "base": v2.ref("L0"), "top": v2.ref("L1"),
            "section_b": col_b, "section_h": col_h, "material": v2.ref("MAT_STEEL"),
        }),
        v2.create("BM", "Beam", {
            "level": v2.ref("L1"), "x1": beam_x1, "y1": 0.0, "x2": beam_x2, "y2": 0.0,
            "section_b": bm_b, "section_h": bm_h, "z_offset": 0.0, "material": v2.ref("MAT_STEEL"),
        }),
        v2.create("FND_CW", "Foundation", {
            "kind": "pad", "host": v2.ref("CW"),
            "width": pad_w, "depth": 0.25, "thickness": pad_t, "material": v2.ref("MAT_CONC"),
        }),
        v2.create("LL", "LineLoad", {
            "host": v2.ref("BM"), "fx": 0.0, "fy": 0.0, "fz": udl, "case": case_name,
        }),
        v2.create("LC", "LoadCombination", {"name": "ULS", "cases": [case_name], "factors": [factor]}),
    )
    bim.apply(d, ops, "portal.json")
    res = bim.json(["solve", d, "--trade", "struct"])

    mids = sorted(m["id"] for m in res["members"])
    if len(res["nodes"]) != 4:
        v2.fail(f"{label}: expected 4 analytical nodes (top-snapped, no stub), got {len(res['nodes'])}: {res['nodes']}")
    if mids != ["BM", "CE", "CW"]:
        v2.fail(f"{label}: expected unsplit members ['BM', 'CE', 'CW'], got {mids}")

    # Cross-check exact portal frame against PyNite (model z -> PyNite y, model y -> PyNite -z)
    m = FEModel3D()
    m.add_node("N0", 0.0, 0.0, 0.0)
    m.add_node("N1", 0.0, col_len, 0.0)
    m.add_node("N2", span, 0.0, 0.0)
    m.add_node("N3", span, col_len, 0.0)
    ca, ciy, ciz, cj = rect_props(col_b, col_h)
    ba, biy, biz, bj = rect_props(bm_b, bm_h)
    m.add_material("Steel", e_mod, g_mod, e_mod / (2 * g_mod) - 1, rho)
    m.add_section("ColSec", ca, ciy, ciz, cj)
    # PyNite is y-up: vertical gravity bending in the x-y plane uses Iz (our model's Iy = b*h^3/12).
    m.add_section("BmSec", ba, biz, biy, bj)
    m.add_member("CW", "N0", "N1", "Steel", "ColSec")
    m.add_member("CE", "N2", "N3", "Steel", "ColSec")
    m.add_member("BM", "N1", "N3", "Steel", "BmSec")
    m.def_support("N0", True, True, True, True, True, True)
    m.def_support("N2", True, True, True, True, True, True)
    w_col = rho * ca * G
    w_bm = rho * ba * G
    m.add_member_dist_load("CW", "FY", -w_col, -w_col, 0.0, col_len, case_name)
    m.add_member_dist_load("CE", "FY", -w_col, -w_col, 0.0, col_len, case_name)
    m.add_member_dist_load("BM", "FY", udl - w_bm, udl - w_bm, 0.0, span, case_name)
    m.add_load_combo("ULS", {case_name: factor})
    m.analyze_linear()

    want_ry0 = float(m.nodes["N0"].RxnFY["ULS"])
    want_ry2 = float(m.nodes["N2"].RxnFY["ULS"])
    want_mz0 = float(m.nodes["N0"].RxnMZ["ULS"])  # in model z-up, PyNite Mz -> model -My (same magnitude)
    nodes = {n["id"]: (n["x"], n["y"], n["z"]) for n in res["nodes"]}
    r_cw = [r for r in res["reactions"] if abs(nodes[r["node"]][0]) < 1e-6][0]
    r_ce = [r for r in res["reactions"] if abs(nodes[r["node"]][0] - span) < 1e-6][0]

    v2.close(r_cw["fz"], want_ry0, 1e-3, f"{label}: CW vertical reaction fz")
    v2.close(r_ce["fz"], want_ry2, 1e-3, f"{label}: CE vertical reaction fz")
    v2.close(abs(r_cw["my"]), abs(want_mz0), 1e-3, f"{label}: CW base moment |my|")

    bm_env = {x["id"]: x for x in res["members"]}["BM"]
    want_bm_m = max(abs(m.members["BM"].min_moment("Mz", "ULS")), abs(m.members["BM"].max_moment("Mz", "ULS")))
    got_bm_m = max(abs(v) for v in bm_env["My"])
    v2.close(got_bm_m, want_bm_m, 1e-3, f"{label}: BM peak |My| vs PyNite")

    # Check eccentric pad bearing pressure q_max under fixed base CW
    n_tot = want_ry0 + factor * conc_rho * pad_w * pad_w * pad_t * G
    want_q = pad_q_max(n_tot, 0.0, want_mz0, pad_w)
    fnd_cw = {f["id"]: f for f in res["foundations"]}["FND_CW"]
    v2.close(fnd_cw["bearing_pressure_pa"], want_q, 1e-3, f"{label}: FND_CW eccentric q_max")


def check_walls_foundations_codes_and_mcp(bim, mcp_bin):
    # 1. Passing two-storey cavity wall + slab + roof (with skylight opening) + partition + strip fnd
    d = bim.project("t16_3_masonry_pass")
    t_clad, rho_clad = 0.10, 1800.0
    t_ins, rho_ins = 0.12, 40.0
    t_core, rho_core, fc_core = 0.20, 1600.0, 7e6
    t_fin, rho_fin = 0.015, 800.0
    wall_len, wall_h = 6.0, 3.0
    slab_q = 4000.0
    roof_t, roof_rho = 0.20, 500.0
    strip_w, strip_t, conc_rho, allow_pa = 0.80, 0.30, 2400.0, 150000.0
    dead_f, live_f = 1.35, 1.50

    # Two-storey single bay (6 x 4 m) with masonry W_G_S/W_1_S loaded by floor slab + roof + LineLoad
    ops = v2.ops_doc(
        v2.create("M_BRICK", "Material", {"name": "Brick", "density": rho_clad, "fc": 10e6, "conductivity": 0.77}),
        v2.create("M_INS", "Material", {"name": "MineralWool", "density": rho_ins, "conductivity": 0.035}),
        v2.create("M_BLOCK", "Material", {"name": "Block", "density": rho_core, "fc": fc_core, "conductivity": 0.50}),
        v2.create("M_PLAST", "Material", {"name": "Plaster", "density": rho_fin, "conductivity": 0.20}),
        v2.create("M_GYP", "Material", {"name": "Gypsum Drywall", "density": 800.0}),
        v2.create("M_ROOF", "Material", {"name": "RoofDeck", "density": roof_rho, "conductivity": 0.03}),
        v2.create("M_CONC", "Material", {"name": "Concrete", "density": conc_rho, "bearing_capacity": allow_pa}),
        v2.create("WT_EXT", "WallType", {
            "layer_thickness": [t_clad, t_ins, t_core, t_fin],
            "layer_material": [v2.ref("M_BRICK"), v2.ref("M_INS"), v2.ref("M_BLOCK"), v2.ref("M_PLAST")],
            "layer_role": ["cladding", "insulation", "core", "finish_int"],
        }),
        v2.create("WT_PART", "WallType", {
            "layer_thickness": [0.10],
            "layer_material": [v2.ref("M_GYP")],
        }),
        v2.create("L0", "Level", {"elevation": 0.0}),
        v2.create("L1", "Level", {"elevation": wall_h}),
        v2.create("L2", "Level", {"elevation": 2 * wall_h}),
        # Ground & upper walls forming a 6 x 4 m box (south wall has a window for lintel + MCP check)
        v2.create("W_G_S", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 0.0, "x2": wall_len, "y2": 0.0, "height": wall_h}),
        v2.create("W_G_N", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": wall_len, "y1": 4.0, "x2": 0.0, "y2": 4.0, "height": wall_h}),
        v2.create("W_G_E", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": wall_len, "y1": 0.0, "x2": wall_len, "y2": 4.0, "height": wall_h}),
        v2.create("W_G_W", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 4.0, "x2": 0.0, "y2": 0.0, "height": wall_h}),
        v2.create("W_G_PART", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_PART"), "x1": 3.0, "y1": 0.0, "x2": 3.0, "y2": 4.0, "height": wall_h}),
        v2.create("W_1_S", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 0.0, "x2": wall_len, "y2": 0.0, "height": wall_h}),
        v2.create("W_1_N", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x1": wall_len, "y1": 4.0, "x2": 0.0, "y2": 4.0, "height": wall_h}),
        v2.create("W_1_E", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x1": wall_len, "y1": 0.0, "x2": wall_len, "y2": 4.0, "height": wall_h}),
        v2.create("W_1_W", "Wall", {"level": v2.ref("L1"), "type": v2.ref("WT_EXT"), "x1": 0.0, "y1": 4.0, "x2": 0.0, "y2": 0.0, "height": wall_h}),
        v2.create("WIN_S", "Opening", {"host": v2.ref("W_G_S"), "kind": "window", "offset": 2.0, "width": 1.2, "height": 1.2, "sill": 0.9, "u_value": 1.1}),
        v2.create("SLAB_1", "Slab", {
            "level": v2.ref("L1"), "material": v2.ref("M_CONC"), "thickness": 0.20,
            "boundary": [0.0, 0.0, wall_len, 0.0, wall_len, 4.0, 0.0, 4.0],
        }),
        v2.create("AL_1", "AreaLoad", {"host": v2.ref("SLAB_1"), "pressure": slab_q, "case": "live"}),
        v2.create("ROOF", "Roof", {"level": v2.ref("L2"), "material": v2.ref("M_ROOF")}),
        v2.create("RP", "RoofPlane", {
            "roof": v2.ref("ROOF"), "boundary": [0.0, 0.0, wall_len, 0.0, wall_len, 4.0, 0.0, 4.0],
            "slope": 0.0, "angle": 0.0, "thickness": roof_t, "base": 0.0,
        }),
        # Skylight opening inside south wall's tributary trapezoid (centroid at (3, 1)): area 1 m^2
        v2.create("RO_1", "RoofOpening", {"host": v2.ref("RP"), "boundary": [2.5, 0.5, 3.5, 0.5, 3.5, 1.5, 2.5, 1.5]}),
        v2.create("FND_S", "Foundation", {
            "kind": "strip", "host": v2.ref("W_G_S"),
            "width": strip_w, "depth": 0.30, "thickness": strip_t, "material": v2.ref("M_CONC"),
        }),
        v2.create("LC_ULS", "LoadCombination", {"name": "ULS", "cases": ["dead", "live"], "factors": [dead_f, live_f]}),
        # Add one steel frame so MCP members[] is non-empty too
        v2.create("M_STEEL", "Material", {"name": "Steel", "E": 210e9, "G": 81e9, "fy": 275e6, "density": 7850.0}),
        v2.create("COL_1", "Column", {"x": 10.0, "y": 0.0, "base": v2.ref("L0"), "top": v2.ref("L1"), "section_b": 0.2, "section_h": 0.2, "material": v2.ref("M_STEEL")}),
    )
    bim.apply(d, ops, "masonry.json")
    res = bim.json(["solve", d, "--trade", "struct"])

    walls_by_id = {w["id"]: w for w in res["walls"]}
    if "W_G_PART" in walls_by_id:
        v2.fail("non-load-bearing gypsum partition W_G_PART must not appear in walls[]")
    for wid in ("W_G_S", "W_1_S", "W_G_N", "W_1_N"):
        if wid not in walls_by_id:
            v2.fail(f"missing load-bearing wall {wid} in walls[]")

    # Closed-form takedown on W_1_S and W_G_S:
    # South trapezoid area of 6x4 box = (2*6 - 4)*4/4 = 8.0 m^2; RoofOpening removes 1.0 m^2 -> 7.0 m^2.
    core_sw_per_m = t_core * rho_core * G * wall_h
    extra_sw_per_m = (t_clad * rho_clad + t_ins * rho_ins + t_fin * rho_fin) * G * wall_h
    roof_per_m = (7.0 * roof_rho * roof_t * G) / wall_len
    slab_per_m = (8.0 * slab_q) / wall_len
    want_w1_axial = dead_f * (core_sw_per_m + roof_per_m)
    want_wg_axial = want_w1_axial + dead_f * core_sw_per_m + live_f * slab_per_m
    slend = wall_h / t_core
    phi = 1.14 * 0.9 - 0.02 * slend
    want_wg_util = want_wg_axial / (phi * (fc_core / 1.5) * t_core)

    v2.close(walls_by_id["W_1_S"]["axial_per_m"], want_w1_axial, 1e-3, "W_1_S axial_per_m")
    v2.close(walls_by_id["W_G_S"]["axial_per_m"], want_wg_axial, 1e-3, "W_G_S axial_per_m")
    v2.close(walls_by_id["W_G_S"]["slenderness"], slend, 1e-6, "W_G_S slenderness")
    v2.close(walls_by_id["W_G_S"]["utilization"], want_wg_util, 1e-3, "W_G_S utilization")

    # Strip foundation receives BOTH storeys' core + cladding/insulation/finish + roof + slab + footing self-weight.
    want_fnd_per_m = want_wg_axial + 2.0 * dead_f * extra_sw_per_m
    want_q = want_fnd_per_m / strip_w + dead_f * conc_rho * strip_t * G
    fnd_s = {f["id"]: f for f in res["foundations"]}["FND_S"]
    v2.close(fnd_s["bearing_pressure_pa"], want_q, 1e-3, "FND_S strip bearing_pressure_pa")
    v2.close(fnd_s["allowable_pa"], allow_pa, 1e-9, "FND_S allowable_pa")
    v2.close(fnd_s["utilization"], want_q / allow_pa, 1e-3, "FND_S utilization")

    # Validate passes on ibc, eurocode, uk-regs (no wall/foundation violations)
    for pack in ("ibc", "eurocode", "uk-regs"):
        v = bim.json(["validate", d, "--standard", pack], ok=(0,))
        if v.get("violations"):
            v2.fail(f"passing masonry model had {pack} violations: {v['violations']}")

    # MCP structural_utilization returns all 4 arrays sorted descending by utilization
    replies = mcp_call(mcp_bin, d, [
        {"method": "tools/call", "params": {"name": "structural_utilization", "arguments": {}}},
    ])
    msg = replies.get(1)
    if not msg or msg.get("error") or msg.get("result", {}).get("isError"):
        v2.fail(f"MCP structural_utilization failed: {msg!r}")
    su = msg["result"].get("structuredContent", {})
    for key, id_key in (("members", "id"), ("lintels", "opening"), ("walls", "id"), ("foundations", "id")):
        arr = su.get(key)
        if not isinstance(arr, list) or not arr:
            v2.fail(f"MCP structural_utilization missing non-empty {key}[]: {su!r}")
        utils = [row["utilization"] for row in arr]
        if utils != sorted(utils, reverse=True):
            v2.fail(f"MCP structural_utilization {key}[] not sorted descending: {arr}")
        if not all(id_key in row and isinstance(row["utilization"], (int, float)) for row in arr):
            v2.fail(f"MCP structural_utilization {key}[] malformed row: {arr}")

    # 2. Overstressed wall + foundation caught by ibc, eurocode, uk-regs
    d_bad = bim.project("t16_3_masonry_fail")
    ops_bad = v2.ops_doc(
        v2.create("M_WEAK", "Material", {"name": "WeakBrick", "density": 1800.0, "fc": 0.3e6}),
        v2.create("M_SOIL_WEAK", "Material", {"name": "SoftClay", "density": 2400.0, "bearing_capacity": 40000.0}),
        v2.create("WT_THIN", "WallType", {"layer_thickness": [0.10], "layer_material": [v2.ref("M_WEAK")]}),
        v2.create("L0", "Level", {"elevation": 0.0}),
        v2.create("W_BAD", "Wall", {"level": v2.ref("L0"), "type": v2.ref("WT_THIN"), "x1": 0.0, "y1": 0.0, "x2": 4.0, "y2": 0.0, "height": 3.0}),
        v2.create("LL_HEAVY", "LineLoad", {"host": v2.ref("W_BAD"), "fz": -50000.0, "case": "dead"}),
        v2.create("FND_BAD", "Foundation", {
            "kind": "strip", "host": v2.ref("W_BAD"),
            "width": 0.40, "depth": 0.30, "thickness": 0.30, "material": v2.ref("M_SOIL_WEAK"),
        }),
        v2.create("LC_ULS", "LoadCombination", {"name": "ULS", "cases": ["dead"], "factors": [1.0]}),
    )
    bim.apply(d_bad, ops_bad, "fail.json")
    for pack in ("ibc", "eurocode", "uk-regs"):
        v = bim.json(["validate", d_bad, "--standard", pack], ok=(1,))
        viols = v.get("violations", [])
        entities = {(x["entity"], "wall" if "wall" in x["rule"] else "fnd" if "foundation" in x["rule"] else x["rule"]) for x in viols}
        if ("W_BAD", "wall") not in entities or ("FND_BAD", "fnd") not in entities:
            v2.fail(f"pack {pack}: expected wall_bearing_max on W_BAD and foundation_bearing_max on FND_BAD, got {viols}")


def main():
    if len(sys.argv) < 3:
        v2.fail("usage: check.py <bim-bin> <bim-mcp-bin>")
    bim = v2.Bim(sys.argv[1])
    mcp_bin = sys.argv[2]

    check_chimney_self_weight(bim)
    check_portal_top_snap_and_pynite(bim, 0.10, 2.30, "dead", "face")
    check_portal_top_snap_and_pynite(bim, 0.00, 2.40, "DL", "center")
    check_walls_foundations_codes_and_mcp(bim, mcp_bin)


if __name__ == "__main__":
    main()
