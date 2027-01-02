"""External analytical-oracle judge for T25.2:
- Mindlin-Reissner 2D slab plate FEM (`slabs[]`) verified against Timoshenko/Mindlin-Reissner
  Navier series for square, rectangular, ultra-thin (shear-locking), self-weight, and center
  point-loaded plates, plus `SlabOpening` flexibility increase.
- EN 1992-1-1 slab-column punching shear (`punching_shear[]`) on interior and edge columns,
  including flagging an overloaded thin flat slab (`utilization > 1.0`).
- Rigid-diaphragm lateral shear-wall distribution (`shear_walls[]`) verifying exact force and
  torsional moment equilibrium and stiffness proportionality across walls authored in opposite
  directions.
- Oakridge House v4 `bim solve --trade struct --json` with valid `slabs`, `punching_shear`,
  and `shear_walls` arrays and all `utilization <= 1.0`.
"""
import json
import math
import os
import subprocess
import sys
import tempfile

G = 9.81
KAPPA_S = 5.0 / 6.0


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def close_rel(got, want, tol, what):
    if not isinstance(got, (int, float)) or not math.isfinite(got):
        fail(f"{what}: non-finite or missing value {got!r}")
    err = abs(got - want) / max(abs(want), 1e-12)
    if err > tol:
        fail(f"{what}: got {got:.6g}, want {want:.6g} (rel err {err:.4%} > {tol:.2%})")


def navier_udl(a, b, t, e, nu, q, terms=61):
    d = e * t**3 / (12.0 * (1.0 - nu**2))
    g = e / (2.0 * (1.0 + nu))
    ds = KAPPA_S * g * t
    w = mx = my = 0.0
    for m in range(1, terms, 2):
        am = m * math.pi / a
        sm = math.sin(am * 0.5 * a)
        for n in range(1, terms, 2):
            bn = n * math.pi / b
            sn = math.sin(bn * 0.5 * b)
            qmn = 16.0 * q / (math.pi**2 * m * n)
            l2 = am * am + bn * bn
            w += qmn * (1.0 / (d * l2 * l2) + 1.0 / (ds * l2)) * sm * sn
            wb = qmn / (d * l2 * l2)
            mx += d * (am * am + nu * bn * bn) * wb * sm * sn
            my += d * (bn * bn + nu * am * am) * wb * sm * sn
    return w, mx, my


def navier_point_defl(a, b, t, e, nu, p, terms=81):
    d = e * t**3 / (12.0 * (1.0 - nu**2))
    g = e / (2.0 * (1.0 + nu))
    ds = KAPPA_S * g * t
    w = 0.0
    for m in range(1, terms, 2):
        am = m * math.pi / a
        sm = math.sin(am * 0.5 * a)
        for n in range(1, terms, 2):
            bn = n * math.pi / b
            sn = math.sin(bn * 0.5 * b)
            pmn = 4.0 * p / (a * b) * sm * sn
            l2 = am * am + bn * bn
            w += pmn * (1.0 / (d * l2 * l2) + 1.0 / (ds * l2)) * sm * sn
    return w


def run_bim(bim, args):
    p = subprocess.run([bim, *args], capture_output=True, text=True, timeout=120)
    if p.returncode != 0:
        fail(f"bim {' '.join(args)} exited {p.returncode}: {p.stderr.strip()[:400]}")
    return p.stdout


def solve_ops(bim, tmp, name, ops):
    proj = os.path.join(tmp, name)
    run_bim(bim, ["init", proj])
    ops_path = os.path.join(tmp, f"{name}.ops.json")
    with open(ops_path, "w") as fh:
        json.dump({"schema": 4, "ops": ops}, fh)
    run_bim(bim, ["apply", proj, ops_path])
    out = run_bim(bim, ["solve", proj, "--trade", "struct", "--json"])
    return json.loads(out)


def create(eid, kind, props):
    return {"op": "create", "id": eid, "kind": kind, "props": props}


def ref(eid):
    return {"ref": eid}


def wall_ring(prefix, level, wt, a, b, height):
    pts = [(0.0, 0.0), (a, 0.0), (a, b), (0.0, b)]
    out = []
    for k in range(4):
        p0, p1 = pts[k], pts[(k + 1) % 4]
        out.append(create(f"{prefix}_{k}", "Wall", {
            "level": ref(level), "type": ref(wt),
            "x1": p0[0], "y1": p0[1], "x2": p1[0], "y2": p1[1], "height": height,
        }))
    return out


def check_plate_udl(bim, tmp, name, a, b, t, e, nu, q, density=0.0, factor=1.0, opening=None):
    g = e / (2.0 * (1.0 + nu))
    ops = [
        create("M_SLAB", "Material", {"name": "Concrete", "E": e, "G": g, "fc": 30e6, "density": density}),
        create("M_WALL", "Material", {"name": "Concrete Wall", "E": 30e9, "G": 12.5e9, "fc": 30e6, "density": 0.0}),
        create("WT", "WallType", {
            "layer_thickness": [0.20], "layer_material": [ref("M_WALL")], "layer_role": ["core"],
        }),
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
    ]
    ops += wall_ring("W", "L0", "WT", a, b, 3.0)
    ops.append(create("S1", "Slab", {
        "level": ref("L1"), "material": ref("M_SLAB"), "thickness": t,
        "boundary": [0.0, 0.0, a, 0.0, a, b, 0.0, b],
    }))
    if opening is not None:
        ops.append(create("OP1", "SlabOpening", {"host": ref("S1"), "boundary": opening}))
    if q != 0.0:
        ops.append(create("AL1", "AreaLoad", {"host": ref("S1"), "pressure": q, "case": "live"}))
    ops.append(create("LC", "LoadCombination", {"name": "ULS", "cases": ["dead", "live"], "factors": [factor, factor]}))
    res = solve_ops(bim, tmp, name, ops)
    slabs = {s["id"]: s for s in res["slabs"]}
    if "S1" not in slabs:
        fail(f"{name}: missing S1 in slabs[]: {res['slabs']}")
    s = slabs["S1"]
    if opening is None:
        q_tot = factor * (q + density * G * t)
        w_ref, mx_ref, my_ref = navier_udl(a, b, t, e, nu, q_tot)
        close_rel(s["deflection_max"], w_ref, 0.015, f"{name} deflection_max")
        close_rel(s["mx_max"], mx_ref, 0.025, f"{name} mx_max")
        close_rel(s["my_max"], my_ref, 0.025, f"{name} my_max")
        print(f"  [ok] {name}: w err={abs(s['deflection_max']-w_ref)/w_ref:.3%}, "
              f"mx err={abs(s['mx_max']-mx_ref)/mx_ref:.3%}, my err={abs(s['my_max']-my_ref)/my_ref:.3%}")
    return s


def check_plate_point_load(bim, tmp):
    a, b, t, e, nu, p = 6.0, 4.0, 0.15, 30e9, 0.25, 50_000.0
    g = e / (2.0 * (1.0 + nu))
    ops = [
        create("M_SLAB", "Material", {"name": "Concrete", "E": e, "G": g, "fc": 30e6, "density": 0.0}),
        create("M_WALL", "Material", {"name": "Concrete Wall", "E": 30e9, "G": 12.5e9, "fc": 30e6, "density": 0.0}),
        create("WT", "WallType", {
            "layer_thickness": [0.20], "layer_material": [ref("M_WALL")], "layer_role": ["core"],
        }),
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
    ]
    ops += wall_ring("W", "L0", "WT", a, b, 3.0)
    ops += [
        create("S1", "Slab", {
            "level": ref("L1"), "material": ref("M_SLAB"), "thickness": t,
            "boundary": [0.0, 0.0, a, 0.0, a, b, 0.0, b],
        }),
        create("PL", "PointLoad", {"x": 0.5 * a, "y": 0.5 * b, "z": 3.0, "fz": -p, "case": "live"}),
        create("LC", "LoadCombination", {"name": "ULS", "cases": ["live"], "factors": [1.0]}),
    ]
    res = solve_ops(bim, tmp, "pt_plate", ops)
    s = res["slabs"][0]
    w_ref = navier_point_defl(a, b, t, e, nu, p)
    close_rel(s["deflection_max"], w_ref, 0.02, "pt_plate deflection_max")
    if s["mx_max"] <= 0.0 or s["my_max"] <= 0.0 or s["mxy_max"] <= 0.0:
        fail(f"pt_plate expected positive moments: {s}")
    print(f"  [ok] pt_plate: w err={abs(s['deflection_max']-w_ref)/w_ref:.3%}, mx={s['mx_max']:.1f}, my={s['my_max']:.1f}")


def check_punching_shear(bim, tmp):
    # 2x2 bay flat slab (12 x 12 m) supported purely on 9 columns (no beams, no walls):
    # 1 interior column, 4 edge columns, 4 corner columns.
    a, b, t, q, fc = 12.0, 12.0, 0.12, 25_000.0, 30e6
    col_b, col_h = 0.25, 0.25
    ops = [
        create("M_CONC", "Material", {"name": "C30 Concrete", "E": 30e9, "G": 12.5e9, "fy": 30e6, "fc": fc, "density": 0.0}),
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("S_FLAT", "Slab", {
            "level": ref("L1"), "material": ref("M_CONC"), "thickness": t,
            "boundary": [0.0, 0.0, a, 0.0, a, b, 0.0, b],
        }),
        create("AL", "AreaLoad", {"host": ref("S_FLAT"), "pressure": q, "case": "live"}),
        create("LC", "LoadCombination", {"name": "ULS", "cases": ["live"], "factors": [1.0]}),
    ]
    col_positions = [
        ("C_INT", 6.0, 6.0),
        ("C_ES", 6.0, 0.125), ("C_EN", 6.0, 11.875),
        ("C_EW", 0.125, 6.0), ("C_EE", 11.875, 6.0),
        ("C_CSW", 0.125, 0.125), ("C_CSE", 11.875, 0.125),
        ("C_CNW", 0.125, 11.875), ("C_CNE", 11.875, 11.875),
    ]
    for cid, cx, cy in col_positions:
        ops.append(create(cid, "Column", {
            "x": cx, "y": cy, "base": ref("L0"), "top": ref("L1"),
            "section_b": col_b, "section_h": col_h, "material": ref("M_CONC"),
        }))
    res = solve_ops(bim, tmp, "punch_thin", ops)
    ps = {r["column"]: r for r in res["punching_shear"]}
    if len(ps) != 9:
        fail(f"expected 9 punching_shear rows, got {len(ps)}: {res['punching_shear']}")

    # Exact EN 1992-1-1 allowable stress check for C30, t=0.12 m, d=0.102 m.
    d = 0.85 * t
    k = min(1.0 + math.sqrt(0.2 / d), 2.0)
    want_allow = max(0.12 * k * (100.0 * 0.01 * (fc / 1e6)) ** (1.0 / 3.0), 0.035 * k**1.5 * math.sqrt(fc / 1e6)) * 1e6
    for cid, row in ps.items():
        close_rel(row["allowable_pa"], want_allow, 1e-6, f"punching {cid} allowable_pa")
        close_rel(row["utilization"], row["shear_pa"] / row["allowable_pa"], 1e-6, f"punching {cid} utilization")
        if row["slab"] != "S_FLAT":
            fail(f"punching {cid} wrong slab: {row}")

    # Interior column carries ~ (1.1x) tributary area 36 m^2 = 900 kN -> V_Ed / (u1 * d) >> v_Rd,c.
    u_int = 2.0 * (col_b + col_h) + 4.0 * math.pi * d
    u_edge = col_b + 2.0 * col_h + 2.0 * math.pi * d
    u_cor = col_b + col_h + math.pi * d
    if ps["C_INT"]["utilization"] <= 1.0:
        fail(f"overloaded thin flat slab must flag C_INT utilization > 1.0, got {ps['C_INT']}")
    # Back-calculated total vertical reaction from nominal punching stresses must equal q * a * b!
    v_int = ps["C_INT"]["shear_pa"] * u_int * d
    v_edges = sum(ps[c]["shear_pa"] * u_edge * d for c in ("C_ES", "C_EN", "C_EW", "C_EE"))
    v_cors = sum(ps[c]["shear_pa"] * u_cor * d for c in ("C_CSW", "C_CSE", "C_CNW", "C_CNE"))
    v_sum = v_int + v_edges + v_cors
    close_rel(v_sum, q * a * b, 0.015, "punching_shear sum(V_Ed) equilibrium")
    print(f"  [ok] punching_shear: C_INT util={ps['C_INT']['utilization']:.2f} (>1.0 flagged), "
          f"sum(V_Ed)={v_sum:.1f} vs {q*a*b:.1f} (err={abs(v_sum - q*a*b)/(q*a*b):.3%})")


def check_shear_walls(bim, tmp):
    e, g, fc = 30e9, 12.5e9, 30e6
    ops = [
        create("M_CONC", "Material", {"name": "Concrete", "E": e, "G": g, "fc": fc, "density": 0.0}),
        create("WT", "WallType", {
            "layer_thickness": [0.20], "layer_material": [ref("M_CONC")], "layer_role": ["core"],
        }),
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        # Two parallel X-walls authored in opposite directions (south 2 m, north 4 m) + two Y-walls (3 m).
        create("W_S", "Wall", {"level": ref("L0"), "type": ref("WT"), "x1": 0.0, "y1": 0.0, "x2": 2.0, "y2": 0.0, "height": 3.0}),
        create("W_N", "Wall", {"level": ref("L0"), "type": ref("WT"), "x1": 4.0, "y1": 6.0, "x2": 0.0, "y2": 6.0, "height": 3.0}),
        create("W_W", "Wall", {"level": ref("L0"), "type": ref("WT"), "x1": 0.0, "y1": 0.0, "x2": 0.0, "y2": 3.0, "height": 3.0}),
        create("W_E", "Wall", {"level": ref("L0"), "type": ref("WT"), "x1": 8.0, "y1": 3.0, "x2": 8.0, "y2": 0.0, "height": 3.0}),
        create("S1", "Slab", {
            "level": ref("L1"), "material": ref("M_CONC"), "thickness": 0.20,
            "boundary": [0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0],
        }),
        # Eccentric lateral point load on slab + horizontal line load along W_S.
        create("PL_LAT", "PointLoad", {"x": 3.0, "y": 4.0, "z": 3.0, "fx": 100_000.0, "fy": 40_000.0, "case": "wind"}),
        create("LL_LAT", "LineLoad", {"host": ref("W_S"), "fx": 10_000.0, "fy": 0.0, "case": "wind"}),
        create("LC_W", "LoadCombination", {"name": "WIND", "cases": ["wind"], "factors": [1.5]}),
    ]
    res = solve_ops(bim, tmp, "shear_walls", ops)
    sw = {w["id"]: w for w in res["shear_walls"]}
    if set(sw) != {"W_S", "W_N", "W_W", "W_E"}:
        fail(f"unexpected shear_walls keys: {res['shear_walls']}")

    fx_tot = 1.5 * (100_000.0 + 10_000.0 * 2.0)
    fy_tot = 1.5 * 40_000.0
    m0_tot = 1.5 * (3.0 * 40_000.0 - 4.0 * 100_000.0 - 0.0 * 20_000.0)

    sum_x = sw["W_S"]["lateral_shear_n"] + sw["W_N"]["lateral_shear_n"]
    sum_y = sw["W_W"]["lateral_shear_n"] + sw["W_E"]["lateral_shear_n"]
    sum_m = (
        0.0 * sw["W_W"]["lateral_shear_n"]
        + 8.0 * sw["W_E"]["lateral_shear_n"]
        - 0.0 * sw["W_S"]["lateral_shear_n"]
        - 6.0 * sw["W_N"]["lateral_shear_n"]
    )
    close_rel(sum_x, fx_tot, 1e-4, "shear_walls sum_x equilibrium")
    close_rel(sum_y, fy_tot, 1e-4, "shear_walls sum_y equilibrium")
    close_rel(sum_m, m0_tot, 1e-4, "shear_walls moment equilibrium")
    if sw["W_N"]["lateral_shear_n"] <= sw["W_S"]["lateral_shear_n"]:
        fail(f"stiffer longer wall W_N must carry more shear than W_S: {sw}")
    for wid, row in sw.items():
        if row["utilization"] <= 0.0 or not math.isfinite(row["utilization"]):
            fail(f"invalid shear wall utilization for {wid}: {row}")
    print(f"  [ok] shear_walls: sum_x={sum_x:.1f} (want {fx_tot:.1f}), sum_y={sum_y:.1f} (want {fy_tot:.1f}), "
          f"sum_m={sum_m:.1f} (want {m0_tot:.1f}), W_N={sw['W_N']['lateral_shear_n']:.1f} > W_S={sw['W_S']['lateral_shear_n']:.1f}")


def check_oakridge(bim, oakridge_dir):
    out = run_bim(bim, ["solve", oakridge_dir, "--trade", "struct", "--json"])
    doc = json.loads(out)
    for key in ("slabs", "punching_shear", "shear_walls"):
        if key not in doc or not isinstance(doc[key], list):
            fail(f"Oakridge struct output missing list `{key}`")
    if not doc["slabs"]:
        fail("Oakridge House slabs[] is empty")
    if not doc["shear_walls"]:
        fail("Oakridge House shear_walls[] is empty")
    for s in doc["slabs"]:
        for f in ("mx_max", "my_max", "mxy_max", "deflection_max", "utilization"):
            val = s.get(f)
            if not isinstance(val, (int, float)) or not math.isfinite(val) or val < 0.0:
                fail(f"Oakridge slab {s['id']} invalid {f}: {val!r}")
        if s["utilization"] > 1.0:
            fail(f"Oakridge slab {s['id']} overstressed: {s}")
    for p in doc["punching_shear"]:
        if p["utilization"] > 1.0:
            fail(f"Oakridge punching_shear overstressed: {p}")
    for w in doc["shear_walls"]:
        if w["utilization"] > 1.0:
            fail(f"Oakridge shear_wall overstressed: {w}")
    first = next((s for s in doc["slabs"] if s["id"] == "SLAB_FIRST"), None)
    if first is None or first["deflection_max"] <= 0.0 or first["mx_max"] <= 0.0:
        fail(f"Oakridge SLAB_FIRST missing or zero FEM response: {first}")
    print(f"  [ok] Oakridge House v4: {len(doc['slabs'])} slabs, {len(doc['punching_shear'])} punching_shear, "
          f"{len(doc['shear_walls'])} shear_walls (SLAB_FIRST w={first['deflection_max']*1000:.2f} mm, "
          f"mx={first['mx_max']:.0f} N·m/m, util={first['utilization']:.3f})")


def main():
    bim, oakridge_dir = sys.argv[1], sys.argv[2]
    with tempfile.TemporaryDirectory(prefix="judge-t252-") as tmp:
        s_sq = check_plate_udl(bim, tmp, "square_udl", 6.0, 6.0, 0.15, 30e9, 0.2, 10_000.0)
        check_plate_udl(bim, tmp, "rect_udl", 8.0, 5.0, 0.20, 30e9, 0.2, 12_000.0)
        check_plate_udl(bim, tmp, "thin_lock", 6.0, 6.0, 0.04, 30e9, 0.2, 1_000.0)
        check_plate_udl(bim, tmp, "self_weight", 6.0, 6.0, 0.20, 30e9, 0.2, 0.0, density=2400.0, factor=1.35)
        s_hole = check_plate_udl(
            bim, tmp, "square_hole", 6.0, 6.0, 0.15, 30e9, 0.2, 10_000.0,
            opening=[2.5, 2.5, 3.5, 2.5, 3.5, 3.5, 2.5, 3.5],
        )
        if s_hole["mx_max"] <= s_sq["mx_max"]:
            fail(f"expected SlabOpening to increase peak bending moment: solid={s_sq}, hole={s_hole}")
        print(f"  [ok] square_hole: mx={s_hole['mx_max']:.1f} > solid {s_sq['mx_max']:.1f}")
        check_plate_point_load(bim, tmp)
        check_punching_shear(bim, tmp)
        check_shear_walls(bim, tmp)
    check_oakridge(bim, oakridge_dir)


if __name__ == "__main__":
    main()
