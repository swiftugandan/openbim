#!/usr/bin/env bash
# Verification for T25.1: Coordinated multi-system MEP router (--all),
# drainage slope/inverts, explicit fittings K-factor library (vs WNTR), and Panelboards.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

tmp=$(mktemp -d -t judge-t251-XXXXXX)
trap 'rm -rf "$tmp"' EXIT

echo "[1/2] Building bim-cli..."
cargo build --manifest-path "$ROOT/Cargo.toml" -q -p bim-cli || fail "cargo build -p bim-cli failed"
[ -x "$CARGO_TARGET_DIR/debug/bim" ] || fail "binary $CARGO_TARGET_DIR/debug/bim not built"
cp "$CARGO_TARGET_DIR/debug/bim" "$tmp/bim"
chmod +x "$tmp/bim"

echo "[2/2] Running T25.1 coordinated MEP, drainage, WNTR fittings, and Panelboard checks..."
"$ROOT/.oracles/py/bin/python" -I - "$tmp/bim" "$tmp" <<'PY'
import json
import math
import os
import subprocess
import sys
import warnings

warnings.filterwarnings("ignore")
import wntr

BIM, TMP = sys.argv[1], sys.argv[2]
NU_EPANET = 1.1e-5 * 0.3048**2
G_EPANET = 32.2 * 0.3048

FITTING_K = {
    "elbow_90": 0.9,
    "elbow_90_lr": 0.6,
    "elbow_90_sr": 1.1,
    "elbow_45": 0.4,
    "tee_through": 0.6,
    "tee_branch": 1.8,
    "gate_valve": 0.2,
    "ball_valve": 0.05,
    "globe_valve": 10.0,
    "check_valve": 2.5,
    "reducer": 0.5,
    "expander": 1.0,
    "entrance": 0.5,
    "exit": 1.0,
}

BREAKERS = [6, 10, 16, 20, 25, 32, 40, 50, 63, 80, 100, 125, 160, 200, 250, 400, 630, 800]


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def run(args, want=0):
    p = subprocess.run([BIM, *args], capture_output=True, text=True, timeout=120)
    if p.returncode != want:
        fail(f"bim {' '.join(args)} exited {p.returncode}, want {want}\nstderr: {p.stderr[-800:]}\nstdout: {p.stdout[-400:]}")
    return p.stdout


def project(name, ops):
    d = os.path.join(TMP, name)
    run(["init", d])
    f = os.path.join(TMP, name + ".json")
    with open(f, "w") as fh:
        json.dump({"schema": 4, "ops": ops}, fh)
    run(["apply", d, f])
    return d


def ref(eid):
    return {"ref": eid}


def create(eid, kind, props):
    return {"op": "create", "id": eid, "kind": kind, "props": props}


def close(actual, expected, rel, what, abs_tol=0.0):
    if not isinstance(actual, (int, float)) or not math.isfinite(actual):
        fail(f"{what}: non-finite value {actual!r}")
    if abs(actual - expected) > rel * abs(expected) + abs_tol:
        err = abs(actual - expected) / max(abs(expected), 1e-300)
        fail(f"{what}: got {actual:.9g}, expected {expected:.9g} (rel err {err:.3e})")


def next_breaker(amps):
    for b in BREAKERS:
        if b + 1e-9 >= amps:
            return b
    return BREAKERS[-1]


# ------------------------------------------------------------------ 1a. Multi-storey route --all (port-only)
def test_route_all_multistorey():
    rho = 998.2
    mu = rho * NU_EPANET
    ops = [
        create("L0", "Level", {"elevation": 0.0, "name": "Ground"}),
        create("L0_SOF", "Level", {"elevation": 2.8, "name": "Ground Soffit"}),
        create("L1", "Level", {"elevation": 3.0, "name": "First"}),
        create("MC", "Material", {"name": "Concrete"}),
        create("S1", "Slab", {
            "level": ref("L1"),
            "boundary": [0.0, 0.0, 10.0, 0.0, 10.0, 8.0, 0.0, 8.0],
            "thickness": 0.2,
            "material": ref("MC"),
        }),
        create("SHAFT", "SlabOpening", {
            "host": ref("S1"),
            "boundary": [0.5, 0.5, 2.5, 0.5, 2.5, 1.5, 0.5, 1.5],
        }),
        create("SP_CORR", "Space", {"level": ref("L0"), "x": 1.5, "y": 1.0, "name": "Service Corridor", "use": "corridor"}),
        create("SP_LIV", "Space", {"level": ref("L0"), "x": 6.0, "y": 5.0, "name": "Living Room", "use": "living"}),
        create("COL1", "Column", {
            "x": 5.0, "y": 4.0, "base": ref("L0"), "top": ref("L0_SOF"),
            "section_b": 0.4, "section_h": 0.4, "material": ref("MC"),
        }),
        # 5 systems across 2 storeys
        create("SYS_CW", "MepSystem", {"name": "CW", "service": "cold_water", "medium": "water", "density": rho, "viscosity": mu}),
        create("CW_SRC", "Port", {"system": ref("SYS_CW"), "x": 1.0, "y": 2.0, "z": 0.8, "kind": "source", "pressure": 350000.0}),
        create("CW_S1", "Port", {"system": ref("SYS_CW"), "x": 8.5, "y": 2.5, "z": 0.9, "kind": "sink", "flow": 0.0003}),
        create("CW_S2", "Port", {"system": ref("SYS_CW"), "x": 8.5, "y": 6.0, "z": 3.9, "kind": "sink", "flow": 0.0002}),

        create("SYS_HW", "MepSystem", {"name": "HW", "service": "hot_water", "medium": "water", "density": 983.0, "viscosity": 0.00047}),
        create("HW_SRC", "Port", {"system": ref("SYS_HW"), "x": 1.3, "y": 2.0, "z": 0.8, "kind": "source", "pressure": 320000.0}),
        create("HW_S1", "Port", {"system": ref("SYS_HW"), "x": 8.5, "y": 3.0, "z": 0.9, "kind": "sink", "flow": 0.0002}),
        create("HW_S2", "Port", {"system": ref("SYS_HW"), "x": 8.5, "y": 6.5, "z": 3.9, "kind": "sink", "flow": 0.0002}),

        create("SYS_DR", "MepSystem", {"name": "DR", "service": "drainage", "medium": "water", "density": 1000.0, "viscosity": 0.001}),
        create("DR_SRC", "Port", {"system": ref("SYS_DR"), "x": 1.6, "y": 2.0, "z": 0.20, "kind": "source", "pressure": 101325.0}),
        create("DR_S1", "Port", {"system": ref("SYS_DR"), "x": 8.5, "y": 3.5, "z": 0.65, "kind": "sink", "flow": 0.0004}),
        create("DR_S2", "Port", {"system": ref("SYS_DR"), "x": 8.5, "y": 5.5, "z": 3.65, "kind": "sink", "flow": 0.0004}),

        create("SYS_SA", "MepSystem", {"name": "SA", "service": "supply_air", "medium": "air", "density": 1.2, "viscosity": 1.81e-5}),
        create("SA_SRC", "Port", {"system": ref("SYS_SA"), "x": 1.9, "y": 2.0, "z": 2.6, "kind": "source", "pressure": 500.0}),
        create("SA_S1", "Port", {"system": ref("SYS_SA"), "x": 8.5, "y": 4.0, "z": 2.6, "kind": "sink", "flow": 0.04}),
        create("SA_S2", "Port", {"system": ref("SYS_SA"), "x": 8.5, "y": 5.0, "z": 5.6, "kind": "sink", "flow": 0.04}),

        create("SYS_EL", "MepSystem", {"name": "EL", "service": "electrical", "medium": "electricity"}),
        create("EL_SRC", "Port", {"system": ref("SYS_EL"), "x": 2.2, "y": 2.0, "z": 1.5, "kind": "source"}),
        create("EL_S1", "Port", {"system": ref("SYS_EL"), "x": 8.5, "y": 4.5, "z": 1.5, "kind": "sink"}),
        create("EL_S2", "Port", {"system": ref("SYS_EL"), "x": 8.5, "y": 7.0, "z": 4.5, "kind": "sink"}),
    ]
    d = project("route_all_multi", ops)

    # CLI flag validation
    run(["route", d], want=2)
    run(["route", d, "--system", "SYS_CW", "--all"], want=2)

    # Dry run preserves document hash
    h0 = run(["hash", d]).strip()
    dry = json.loads(run(["route", d, "--all", "--dry-run", "--json"]))
    if dry.get("all") is not True or dry.get("dry_run") is not True:
        fail(f"unexpected dry-run JSON: {dry}")
    if len(dry.get("systems", [])) != 5 or not dry.get("synthesized_segments"):
        fail(f"dry-run did not plan 5 systems: {dry}")
    if run(["hash", d]).strip() != h0:
        fail("bim route --all --dry-run mutated document hash")

    # Actual coordinated multi-system routing
    res = json.loads(run(["route", d, "--all", "--json"]))
    chase = res.get("chase")
    if not (isinstance(chase, list) and 0.5 <= chase[0] <= 2.5 and 0.5 <= chase[1] <= 1.5):
        fail(f"expected auto-discovered chase inside SHAFT [0.5..2.5, 0.5..1.5], got {chase}")
    if res.get("total_clashes") != 0 or res.get("cross_system_clashes") != 0:
        fail(f"coordinated route --all reported clashes: total={res.get('total_clashes')}, cross={res.get('cross_system_clashes')}")

    # Verify bim clash exits 0 with zero hard clashes
    clash = json.loads(run(["clash", d, "--json"], want=0))
    if clash.get("hard"):
        fail(f"bim clash reported hard clashes after route --all: {clash['hard']}")

    # Idempotency check
    rerun = json.loads(run(["route", d, "--all", "--json"]))
    if rerun.get("synthesized_segments"):
        fail(f"second route --all synthesized duplicates: {rerun['synthesized_segments']}")
    if rerun.get("total_clashes") != 0 or rerun.get("cross_system_clashes") != 0:
        fail(f"second route --all introduced clashes: {rerun}")
    run(["clash", d, "--json"], want=0)

    # Solve MEP: continuity ~0 and all drainage segments invert_ok=true
    mep = json.loads(run(["solve", d, "--trade", "mep", "--json"]))
    if abs(mep["continuity_residual"]) > 1e-9:
        fail(f"continuity_residual too large: {mep['continuity_residual']}")
    dr_segs = [s for s in mep["segments"] if s["service"] == "drainage"]
    if not dr_segs:
        fail("expected solved drainage segments")
    for s in dr_segs:
        if s.get("invert_ok") is not True:
            fail(f"routed drainage segment failed invert_ok: {s}")
    print(f"  [ok] route --all multi-storey (5 systems, chase={chase}, 0 hard clashes, {len(dr_segs)} drainage runs invert_ok)")


# ------------------------------------------------------------------ 1b. Existing overlapping segments
def test_route_all_existing_overlap():
    ops = [
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("MC", "Material", {"name": "Concrete"}),
        create("COL", "Column", {
            "x": 4.0, "y": 2.0, "base": ref("L0"), "top": ref("L1"),
            "section_b": 0.4, "section_h": 0.4, "material": ref("MC"),
        }),
    ]
    defs = [
        ("CW", "cold_water", "water", {"density": 998.2, "viscosity": 0.001}, "round", {"diameter": 0.06}, 1.6, 2.4, 1.0, 1.0),
        ("HW", "hot_water", "water", {"density": 983.0, "viscosity": 0.00047}, "round", {"diameter": 0.06}, 2.4, 1.6, 1.0, 1.0),
        ("DR", "drainage", "water", {"density": 1000.0, "viscosity": 0.001}, "round", {"diameter": 0.10}, 1.8, 2.2, 0.7, 0.5),
        ("SA", "supply_air", "air", {"density": 1.2, "viscosity": 1.81e-5}, "rect", {"width": 0.30, "height": 0.15}, 2.0, 2.0, 1.0, 1.0),
        ("EL", "electrical", "electricity", {}, "round", {"diameter": 0.03}, 2.2, 1.8, 1.0, 1.0),
    ]
    for sid, svc, med, extra, shp, dim, y0, y1, z, z_end in defs:
        ops.append(create(sid, "MepSystem", {"name": sid, "service": svc, "medium": med, **extra}))
        src_p = {"pressure": 300000.0} if med != "electricity" else {}
        snk_p = {"flow": 0.001 if med == "water" else 0.04} if med != "electricity" else {}
        ops.append(create(f"{sid}_A", "Port", {"system": ref(sid), "x": 0.0, "y": y0, "z": z, "kind": "source", **src_p}))
        ops.append(create(f"{sid}_B", "Port", {"system": ref(sid), "x": 8.0, "y": y1, "z": z_end, "kind": "sink", **snk_p}))
        ops.append(create(f"{sid}_S", "Segment", {"from": ref(f"{sid}_A"), "to": ref(f"{sid}_B"), "shape": shp, "roughness": 0.000045, **dim}))

    d = project("route_all_existing", ops)
    # Before routing: massive clashes with COL and overlapping straight segments
    run(["clash", d, "--json"], want=1)
    res = json.loads(run(["route", d, "--all", "--json"]))
    if res["total_clashes"] != 0 or res["cross_system_clashes"] != 0:
        fail(f"existing overlap route --all had clashes: {res}")
    clash = json.loads(run(["clash", d, "--json"], want=0))
    if clash["hard"]:
        fail(f"hard clashes remain after route --all on existing segments: {clash['hard']}")
    print("  [ok] route --all existing overlapping segments resolved to 0 hard clashes")


# ------------------------------------------------------------------ 2. Drainage slope & invert verification
def test_drainage_slopes():
    ops = [
        create("DR", "MepSystem", {"name": "DR", "service": "drainage", "medium": "water", "density": 1000.0, "viscosity": 0.001}),
        create("CW", "MepSystem", {"name": "CW", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001}),
        create("p0", "Port", {"system": ref("DR"), "x": 0.0, "y": 0.0, "z": 1.0, "kind": "source", "pressure": 101325.0}),
        create("p_ok", "Port", {"system": ref("DR"), "x": 10.0, "y": 0.0, "z": 0.75, "kind": "sink", "flow": 0.001}),
        create("p_flat", "Port", {"system": ref("DR"), "x": 10.0, "y": 1.0, "z": 1.0, "kind": "sink", "flow": 0.001}),
        create("p_up", "Port", {"system": ref("DR"), "x": 10.0, "y": 2.0, "z": 1.15, "kind": "sink", "flow": 0.001}),
        create("p_shallow", "Port", {"system": ref("DR"), "x": 10.0, "y": 3.0, "z": 0.95, "kind": "sink", "flow": 0.001}),
        create("p_inv_ok", "Port", {"system": ref("DR"), "x": 10.0, "y": 4.0, "z": 1.0, "kind": "sink", "flow": 0.001}),
        create("p_cust_fail", "Port", {"system": ref("DR"), "x": 10.0, "y": 5.0, "z": 0.80, "kind": "sink", "flow": 0.001}),
        create("p_trap", "Port", {"system": ref("DR"), "x": 10.0, "y": 6.0, "z": 0.75, "kind": "sink", "flow": 0.001}),
        create("s_ok", "Segment", {"from": ref("p0"), "to": ref("p_ok"), "shape": "round", "diameter": 0.1, "roughness": 1.5e-4}),
        create("s_flat", "Segment", {"from": ref("p0"), "to": ref("p_flat"), "shape": "round", "diameter": 0.1, "roughness": 1.5e-4}),
        create("s_up", "Segment", {"from": ref("p0"), "to": ref("p_up"), "shape": "round", "diameter": 0.1, "roughness": 1.5e-4}),
        create("s_shallow", "Segment", {"from": ref("p0"), "to": ref("p_shallow"), "shape": "round", "diameter": 0.1, "roughness": 1.5e-4}),
        create("s_inv_ok", "Segment", {"from": ref("p0"), "to": ref("p_inv_ok"), "shape": "round", "diameter": 0.1, "roughness": 1.5e-4, "invert_start": 0.95, "invert_end": 0.65}),
        create("s_cust_fail", "Segment", {"from": ref("p0"), "to": ref("p_cust_fail"), "shape": "round", "diameter": 0.1, "roughness": 1.5e-4, "slope": 0.03}),
        create("s_trap", "Segment", {"from": ref("p0"), "to": ref("p_trap"), "shape": "round", "diameter": 0.1, "roughness": 1.5e-4, "waypoints": [5.0, 6.0, 1.2]}),
        create("c0", "Port", {"system": ref("CW"), "x": 0.0, "y": 0.0, "z": 2.0, "kind": "source", "pressure": 300000.0}),
        create("c1", "Port", {"system": ref("CW"), "x": 5.0, "y": 0.0, "z": 2.0, "kind": "sink", "flow": 0.001}),
        create("s_cw", "Segment", {"from": ref("c0"), "to": ref("c1"), "shape": "round", "diameter": 0.05, "roughness": 4.5e-5}),
    ]
    d = project("drainage_slopes", ops)
    mep = json.loads(run(["solve", d, "--trade", "mep", "--json"]))
    segs = {s["id"]: s for s in mep["segments"]}

    close(segs["s_ok"]["slope"], 0.025, 1e-6, "s_ok slope")
    if segs["s_ok"]["invert_ok"] is not True:
        fail("s_ok should be invert_ok=true")

    close(segs["s_flat"]["slope"], 0.0, 1e-9, "s_flat slope", abs_tol=1e-9)
    if segs["s_flat"]["invert_ok"] is not False:
        fail("s_flat should be invert_ok=false")

    close(segs["s_up"]["slope"], -0.15 / math.hypot(10.0, 2.0), 1e-6, "s_up slope")
    if segs["s_up"]["invert_ok"] is not False:
        fail("s_up should be invert_ok=false")

    close(segs["s_shallow"]["slope"], 0.05 / math.hypot(10.0, 3.0), 1e-6, "s_shallow slope")
    if segs["s_shallow"]["invert_ok"] is not False:
        fail("s_shallow should be invert_ok=false")

    close(segs["s_inv_ok"]["slope"], 0.30 / math.hypot(10.0, 4.0), 1e-6, "s_inv_ok slope")
    if segs["s_inv_ok"]["invert_ok"] is not True:
        fail("s_inv_ok should be invert_ok=true")

    if segs["s_cust_fail"]["invert_ok"] is not False:
        fail("s_cust_fail should be invert_ok=false")

    if segs["s_trap"]["invert_ok"] is not False:
        fail("s_trap (backfall waypoint) should be invert_ok=false")

    if segs["s_cw"]["slope"] is not None or segs["s_cw"]["invert_ok"] is not True:
        fail(f"non-drainage s_cw expected slope=null, invert_ok=true, got {segs['s_cw']}")
    print("  [ok] drainage slope & invert verification exact across pass/flat/uphill/shallow/custom/trap cases")


# ------------------------------------------------------------------ 3. Fittings K-factor vs WNTR (< 1%)
def test_fittings_vs_wntr():
    rho = 998.2
    mu = rho * NU_EPANET
    ports = {
        "n0": ((0.0, 0.0, 0.0), "source", 500000.0, 0.0),
        "n1": ((30.0, 0.0, 0.0), "junction", None, 0.0),
        "n2": ((30.0, 30.0, 0.0), "sink", None, 0.012),
        "n3": ((60.0, 0.0, 0.0), "sink", None, 0.008),
    }
    pipes = [
        ("p1", "n0", "n1", 0.1, 4.5e-5, 0.5, ["entrance", "gate_valve", "elbow_90_lr", "tee_through"], [[15.0, 0.0, 0.0]]),
        ("p2", "n1", "n2", 0.08, 4.5e-5, 0.0, ["tee_branch", "check_valve", "elbow_90_sr", "reducer", "elbow_45"], [[30.0, 15.0, 0.0]]),
        ("p3", "n1", "n3", 0.08, 1.5e-5, 0.2, ["ball_valve", "globe_valve", "expander", "elbow_90", "exit"], [[45.0, 0.0, 0.0], [45.0, 10.0, 0.0], [60.0, 10.0, 0.0]]),
        # Parallel loop edge using elbow_90 waypoint bend
        ("p4", "n0", "n2", 0.1, 4.5e-5, 0.0, ["elbow_90", "gate_valve"], [[0.0, 30.0, 0.0]]),
    ]

    ops = [create("W", "MepSystem", {"name": "W", "service": "cold_water", "medium": "water", "density": rho, "viscosity": mu})]
    for pid, (xyz, kind, p_fix, q) in ports.items():
        pr = {"system": ref("W"), "x": xyz[0], "y": xyz[1], "z": xyz[2], "kind": kind}
        if p_fix is not None:
            pr["pressure"] = p_fix
        if kind == "sink":
            pr["flow"] = q
        ops.append(create(pid, "Port", pr))

    wn = wntr.network.WaterNetworkModel()
    wn.options.hydraulic.inpfile_units = "LPS"
    wn.options.hydraulic.headloss = "D-W"
    wn.options.hydraulic.accuracy = 1e-8
    wn.options.hydraulic.trials = 500
    for pid, (_, kind, p_fix, q) in ports.items():
        if kind == "source":
            wn.add_reservoir(pid, base_head=p_fix / (rho * G_EPANET))
        else:
            wn.add_junction(pid, base_demand=q, elevation=0.0)

    for sid, a, b, diam, eps, base_k, fittings, wps in pipes:
        flat_wps = [c for pt in wps for c in pt]
        ops.append(create(sid, "Segment", {
            "from": ref(a), "to": ref(b), "shape": "round", "diameter": diam, "roughness": eps,
            "minor_k": base_k, "fittings": fittings, "waypoints": flat_wps,
        }))
        pts = [list(ports[a][0])] + wps + [list(ports[b][0])]
        length = sum(math.dist(pts[i], pts[i + 1]) for i in range(len(pts) - 1))
        # Compute automatic bend elbow K
        dirs = []
        for i in range(len(pts) - 1):
            dvec = [pts[i + 1][k] - pts[i][k] for k in range(3)]
            lvec = math.sqrt(sum(c * c for c in dvec))
            if lvec > 1e-9:
                dirs.append([c / lvec for c in dvec])
        elbow_k = 0.0
        for i in range(len(dirs) - 1):
            cos_a = max(-1.0, min(1.0, sum(dirs[i][k] * dirs[i + 1][k] for k in range(3))))
            theta = math.acos(cos_a)
            if theta > 1e-3:
                elbow_k += 0.9 * (theta / (math.pi / 2.0))
        total_k = base_k + elbow_k + sum(FITTING_K[f] for f in fittings)
        wn.add_pipe(sid, a, b, length=length, diameter=diam, roughness=eps, minor_loss=total_k)

    d = project("fittings_wntr", ops)
    mep = json.loads(run(["solve", d, "--trade", "mep", "--json"]))
    sim = wntr.sim.EpanetSimulator(wn).run_sim(file_prefix=os.path.join(TMP, "wntr_net"))
    w_head = sim.node["head"].iloc[0].to_dict()
    w_flow = sim.link["flowrate"].iloc[0].to_dict()

    segs = {s["id"]: s for s in mep["segments"]}
    p_out = {p["id"]: p["pressure"] for p in mep["ports"]}
    for sid, a, b, *_ in pipes:
        close(segs[sid]["flow"], float(w_flow[sid]), 0.01, f"{sid} flow vs WNTR", abs_tol=1e-6)
        want_dp = (float(w_head[a]) - float(w_head[b])) * rho * G_EPANET
        close(segs[sid]["dp"], want_dp, 0.01, f"{sid} dp vs WNTR", abs_tol=20.0)
    for pid, (_, kind, *_) in ports.items():
        want_p = float(w_head[pid]) * rho * G_EPANET
        close(p_out[pid], want_p, 0.01, f"{pid} pressure vs WNTR", abs_tol=20.0)

    # Unknown fitting must be rejected (exit 2).
    bad_ops = ops + [
        create("s_bad", "Segment", {
            "from": ref("n0"), "to": ref("n1"), "shape": "round", "diameter": 0.05, "roughness": 1e-5,
            "fittings": ["nonexistent_valve"],
        })
    ]
    d_bad = project("fittings_bad", bad_ops)
    run(["solve", d_bad, "--trade", "mep", "--json"], want=2)
    print("  [ok] Darcy-Weisbach + explicit fittings K-factors match WNTR within < 1% (and unknown fitting rejected)")


# ------------------------------------------------------------------ 4. Electrical Panelboards
def test_panelboards():
    ops = [
        create("L0", "Level", {"elevation": 0.0}),
        create("EL", "MepSystem", {"name": "EL", "service": "electrical", "medium": "electricity"}),
        create("ld1", "Port", {"system": ref("EL"), "kind": "sink"}),
        create("ld2", "Port", {"system": ref("EL"), "kind": "sink"}),
        create("ld3", "Port", {"system": ref("EL"), "kind": "sink"}),
        # 1-phase panel, default demand_factor 0.8: P_conn = 8000 W, P_dem = 6400 W, I = 6400/230 = 27.826 A -> 32 A breaker
        create("PB_1PH", "Panelboard", {
            "system": ref("EL"), "level": ref("L0"), "x": 0.0, "y": 0.0, "z": 1.5,
            "voltage": 230.0, "max_amps": 63.0,
        }),
        # 3-phase panel, demand_factor 0.9, overloaded: P_conn = 50000 W, P_dem = 45000 W, I = 45000/(sqrt(3)*400) = 64.9519 A -> 80 A breaker, max 63 A -> util = 1.031
        create("PB_3PH", "Panelboard", {
            "system": ref("EL"), "level": ref("L0"), "x": 1.0, "y": 0.0, "z": 1.5,
            "voltage": 400.0, "max_amps": 63.0, "demand_factor": 0.9, "phases": 3,
        }),
        create("C1", "Circuit", {
            "panel": ref("PB_1PH"), "voltage": 230.0, "loads": [ref("ld1"), ref("ld2")],
            "load_watts": [3500.0, 2000.0], "conductor_area": 4e-6, "resistivity": 1.72e-8, "length": 15.0,
        }),
        create("C2", "Circuit", {
            "panel": ref("PB_1PH"), "voltage": 230.0, "loads": [ref("ld3")],
            "load_watts": [2500.0], "conductor_area": 2.5e-6, "resistivity": 1.72e-8, "length": 12.0,
        }),
        create("C3", "Circuit", {
            "panel": ref("PB_3PH"), "voltage": 400.0, "loads": [ref("ld1"), ref("ld2")],
            "load_watts": [30000.0, 20000.0], "conductor_area": 1.6e-5, "resistivity": 1.72e-8, "length": 25.0,
        }),
    ]
    d = project("panelboards", ops)
    mep = json.loads(run(["solve", d, "--trade", "mep", "--json"]))
    pbs = {p["id"]: p for p in mep.get("panelboards", [])}
    want_keys = ["id", "voltage", "connected_watts", "demand_watts", "demand_amps", "max_amps", "breaker_amps", "utilization"]

    for pid in ("PB_1PH", "PB_3PH"):
        if pid not in pbs:
            fail(f"missing panelboard {pid} in {mep}")
        if list(pbs[pid].keys()) != want_keys:
            fail(f"panelboard {pid} keys {list(pbs[pid].keys())} != {want_keys}")

    p1 = pbs["PB_1PH"]
    i1 = 6400.0 / 230.0
    close(p1["connected_watts"], 8000.0, 1e-9, "PB_1PH connected_watts")
    close(p1["demand_watts"], 6400.0, 1e-9, "PB_1PH demand_watts")
    close(p1["demand_amps"], i1, 1e-9, "PB_1PH demand_amps")
    if p1["breaker_amps"] != next_breaker(i1):
        fail(f"PB_1PH breaker_amps {p1['breaker_amps']} != {next_breaker(i1)}")
    close(p1["utilization"], i1 / 63.0, 1e-9, "PB_1PH utilization")

    p3 = pbs["PB_3PH"]
    i3 = 45000.0 / (math.sqrt(3.0) * 400.0)
    close(p3["connected_watts"], 50000.0, 1e-9, "PB_3PH connected_watts")
    close(p3["demand_watts"], 45000.0, 1e-9, "PB_3PH demand_watts")
    close(p3["demand_amps"], i3, 1e-9, "PB_3PH demand_amps")
    if p3["breaker_amps"] != next_breaker(i3):
        fail(f"PB_3PH breaker_amps {p3['breaker_amps']} != {next_breaker(i3)}")
    close(p3["utilization"], i3 / 63.0, 1e-9, "PB_3PH utilization")
    if p3["utilization"] <= 1.0:
        fail(f"PB_3PH should show overload utilization > 1.0, got {p3['utilization']}")
    print("  [ok] Panelboard 1-phase, 3-phase, demand factors, standard breaker sizing & overload utilization exact")


test_route_all_multistorey()
test_route_all_existing_overlap()
test_drainage_slopes()
test_fittings_vs_wntr()
test_panelboards()
print("T25.1 judge: all checks passed")
PY
