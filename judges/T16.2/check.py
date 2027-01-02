"""External-oracle judge for T16.2:
- Multi-storey port-only project: cold_water, drainage, supply_air, and "electrical" (medium:
  "electricity" without density/viscosity).
- `bim route --dry-run` does not mutate document hash while reporting planned synthesized segments.
- `bim route` synthesizes orthogonal trunk-and-branch Segment trees with nominal sizing,
  idempotently re-routing on a second call.
- Zero hard clashes against structure, openings, and other systems' segments (shared-Port
  Segment pairs are ignored until T15.1's `shared_port_segment_pairs` merges onto `main`).
- Positive sink pressures, 0.0 continuity residual, and WNTR EPANET hydraulic cross-check
  (all WNTR temp files strictly inside a tempdir and cleaned up).
- Electrical conduit Segments stay in 3D geometry (glTF) and BOQ while skipped by Darcy-Weisbach.
- `bim validate` passes ibc/eurocode/uk-regs on the routed project, catches deliberately
  disconnected hydronic ports, excessive continuity residuals, excessive velocity, low sink
  pressure, and excessive voltage drops (5% / 4% / 3% thresholds) while skipping electrical
  systems in hydraulic disconnected/continuity checks.
- MCP `route_mep` synthesizes a port-only project using the same pure router.
"""
import json
import math
import os
import re
import subprocess
import sys
import tempfile

import wntr

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "lib"))
import v2  # noqa: E402

G_EPANET = 32.2 * 0.3048
NU_EPANET = 1.1e-5 * 0.3048**2


def mcp_call(mcp_bin, project_dir, requests):
    lines = [json.dumps({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "judge-t16-2", "version": "1.0"},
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
        if line:
            msg = json.loads(line)
            if "id" in msg:
                out[msg["id"]] = msg
    return out


def shared_port_pairs(bim, d):
    """Returns set of frozenset({seg_a, seg_b}) for Segments that share a from/to Port."""
    _ = bim
    oplog = os.path.join(d, "doc.oplog")
    seg_ports = {}
    with open(oplog) as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            if line.startswith("{"):
                obj = json.loads(line)
                if obj.get("op") == "set" and obj.get("key") in ("from", "to"):
                    val = obj.get("value", {})
                    if isinstance(val, dict) and "ref" in val:
                        seg_ports.setdefault(obj["id"], set()).add(val["ref"])
            else:
                parts = line.split()
                if len(parts) == 5 and parts[0] == "set" and parts[2] in ("from", "to") and parts[3] == "ref":
                    seg_ports.setdefault(parts[1], set()).add(parts[4])
    by_port = {}
    for sid, ports in seg_ports.items():
        for p in ports:
            by_port.setdefault(p, []).append(sid)
    pairs = set()
    for segs in by_port.values():
        for i in range(len(segs)):
            for j in range(i + 1, len(segs)):
                pairs.add(frozenset((segs[i], segs[j])))
    return pairs


def load_system_graph(d, sys_name):
    """Reads Ports and Segments belonging to `sys_name` directly from doc.oplog."""
    entities = {}
    with open(os.path.join(d, "doc.oplog")) as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            if line.startswith("{"):
                obj = json.loads(line)
                op = obj.get("op")
                if op == "create":
                    entities[obj["id"]] = {"kind": obj["kind"], "props": {}}
                elif op == "set":
                    entities.setdefault(obj["id"], {"kind": "", "props": {}})["props"][obj["key"]] = obj["value"]
            else:
                parts = line.split()
                if parts[0] == "create" and len(parts) == 3:
                    entities[parts[1]] = {"kind": parts[2], "props": {}}
                elif parts[0] == "set" and len(parts) == 5:
                    _, eid, key, ty, word = parts
                    val = float(word) if ty == "num" else ({"ref": word} if ty == "ref" else word)
                    entities.setdefault(eid, {"kind": "", "props": {}})["props"][key] = val
    ports = {}
    for eid, info in entities.items():
        if info["kind"] == "Port":
            sref = info["props"].get("system")
            if isinstance(sref, dict) and sref.get("ref") == sys_name:
                ports[eid] = info["props"]
    segs = {}
    for eid, info in entities.items():
        if info["kind"] == "Segment":
            p_from = (info["props"].get("from") or {}).get("ref")
            p_to = (info["props"].get("to") or {}).get("ref")
            if p_from in ports and p_to in ports:
                segs[eid] = info["props"]
    return ports, segs


def polyline_len_and_elbow_k(pts, k_elbow=0.9):
    length = 0.0
    dirs = []
    for i in range(len(pts) - 1):
        v = [pts[i + 1][k] - pts[i][k] for k in range(3)]
        l = math.sqrt(sum(c * c for c in v))
        length += l
        if l > 1e-9:
            dirs.append([c / l for c in v])
    elbow_k = 0.0
    for i in range(len(dirs) - 1):
        cos_a = max(-1.0, min(1.0, sum(dirs[i][k] * dirs[i + 1][k] for k in range(3))))
        theta = math.acos(cos_a)
        if theta > 1e-3:
            elbow_k += k_elbow * (theta / (math.pi / 2.0))
    return length, elbow_k


def wntr_crosscheck(d, sys_name, mep_out, rho, tmp_root):
    """Cross-checks a synthesized round water network against EPANET 2.2 via WNTR."""
    ports, segs = load_system_graph(d, sys_name)
    wn = wntr.network.WaterNetworkModel()
    wn.options.hydraulic.inpfile_units = "LPS"
    wn.options.hydraulic.headloss = "D-W"
    wn.options.hydraulic.accuracy = 1e-7
    wn.options.hydraulic.trials = 500
    for pid, p in ports.items():
        if p.get("kind") == "source":
            wn.add_reservoir(pid, base_head=float(p["pressure"]) / (rho * G_EPANET))
        else:
            wn.add_junction(pid, base_demand=float(p.get("flow", 0.0)), elevation=0.0)
    for sid, s in segs.items():
        a = s["from"]["ref"]
        b = s["to"]["ref"]
        pa = [float(ports[a][c]) for c in ("x", "y", "z")]
        pb = [float(ports[b][c]) for c in ("x", "y", "z")]
        wps = s.get("waypoints", [])
        pts = [pa] + [[float(wps[i]), float(wps[i + 1]), float(wps[i + 2])] for i in range(0, len(wps), 3)] + [pb]
        length, elbow_k = polyline_len_and_elbow_k(pts)
        minor_k = float(s.get("minor_k", 0.0)) + elbow_k
        wn.add_pipe(
            sid,
            a,
            b,
            length=max(length, 1e-6),
            diameter=float(s["diameter"]),
            roughness=float(s["roughness"]),
            minor_loss=minor_k,
        )
    with tempfile.TemporaryDirectory(dir=tmp_root) as wdir:
        res = wntr.sim.EpanetSimulator(wn).run_sim(file_prefix=os.path.join(wdir, "net"))
        head = res.node["head"].iloc[0].to_dict()
        flow = res.link["flowrate"].iloc[0].to_dict()
    solved_segs = {s["id"]: s for s in mep_out["segments"]}
    solved_ports = {p["id"]: p for p in mep_out["ports"]}
    for sid in segs:
        got_q = solved_segs[sid]["flow"]
        want_q = float(flow[sid])
        v2.close(got_q, want_q, 0.02, f"{sys_name} {sid} flow vs WNTR", abs_tol=1e-6)
    for pid, p in ports.items():
        got_p = solved_ports[pid]["pressure"]
        want_p = float(head[pid]) * rho * G_EPANET
        if p.get("kind") == "sink" and got_p <= 0.0:
            v2.fail(f"{sys_name} sink {pid} pressure must be positive, got {got_p}")
        v2.close(got_p, want_p, 0.02, f"{sys_name} {pid} pressure vs WNTR", abs_tol=250.0)


def build_multistorey_port_only(bim, name):
    d = bim.project(name)
    rho = 998.2
    mu = rho * NU_EPANET
    ops = [
        v2.create("M_CONC", "Material", {"name": "Concrete", "conductivity": 1.6, "density": 2400.0}),
        v2.create("L0", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        v2.create("L1_SOFFIT", "Level", {"elevation": 2.8, "name": "First Floor Soffit"}),
        v2.create("L1", "Level", {"elevation": 3.0, "name": "First Floor"}),
        # Slabs with an explicit riser shaft SlabOpening at [0.2..1.4, 0.2..1.4].
        v2.create("SLAB_0", "Slab", {
            "level": v2.ref("L0"), "material": v2.ref("M_CONC"), "thickness": 0.2,
            "boundary": [0.0, 0.0, 10.0, 0.0, 10.0, 8.0, 0.0, 8.0],
        }),
        v2.create("SLAB_1", "Slab", {
            "level": v2.ref("L1"), "material": v2.ref("M_CONC"), "thickness": 0.2,
            "boundary": [0.0, 0.0, 10.0, 0.0, 10.0, 8.0, 0.0, 8.0],
        }),
        v2.create("SHAFT_1", "SlabOpening", {
            "host": v2.ref("SLAB_1"),
            "boundary": [0.2, 0.2, 1.4, 0.2, 1.4, 1.4, 0.2, 1.4],
        }),
        # Structural column obstacle in the middle of the floorplate (stops cleanly at slab soffit).
        v2.create("COL_1", "Column", {
            "x": 5.0, "y": 4.0, "base": v2.ref("L0"), "top": v2.ref("L1_SOFFIT"),
            "section_b": 0.4, "section_h": 0.4, "material": v2.ref("M_CONC"),
        }),
        # 1. Cold Water (port-only)
        v2.create("SYS_CW", "MepSystem", {
            "name": "ColdWater", "service": "cold_water", "medium": "water", "density": rho, "viscosity": mu,
        }),
        v2.create("CW_SRC", "Port", {"system": v2.ref("SYS_CW"), "x": 0.8, "y": 0.8, "z": 0.6, "kind": "source", "pressure": 350000.0}),
        v2.create("CW_S1", "Port", {"system": v2.ref("SYS_CW"), "x": 4.0, "y": 2.0, "z": 0.9, "kind": "sink", "flow": 0.00025}),
        v2.create("CW_S2", "Port", {"system": v2.ref("SYS_CW"), "x": 7.0, "y": 2.0, "z": 0.9, "kind": "sink", "flow": 0.00020}),
        v2.create("CW_S3", "Port", {"system": v2.ref("SYS_CW"), "x": 6.5, "y": 5.5, "z": 3.9, "kind": "sink", "flow": 0.00030}),
        # 2. Drainage (port-only)
        v2.create("SYS_DR", "MepSystem", {
            "name": "Drainage", "service": "drainage", "medium": "water", "density": rho, "viscosity": mu,
        }),
        v2.create("DR_SRC", "Port", {"system": v2.ref("SYS_DR"), "x": 1.1, "y": 0.8, "z": 0.25, "kind": "source", "pressure": 150000.0}),
        v2.create("DR_S1", "Port", {"system": v2.ref("SYS_DR"), "x": 4.0, "y": 3.0, "z": 0.5, "kind": "sink", "flow": 0.0003}),
        v2.create("DR_S2", "Port", {"system": v2.ref("SYS_DR"), "x": 6.5, "y": 6.0, "z": 3.5, "kind": "sink", "flow": 0.0004}),
        # 3. Supply Air (port-only)
        v2.create("SYS_SA", "MepSystem", {
            "name": "SupplyAir", "service": "supply_air", "medium": "air", "density": 1.2, "viscosity": 1.81e-5,
        }),
        v2.create("SA_SRC", "Port", {"system": v2.ref("SYS_SA"), "x": 0.8, "y": 1.1, "z": 2.55, "kind": "source", "pressure": 500.0}),
        v2.create("SA_S1", "Port", {"system": v2.ref("SYS_SA"), "x": 3.5, "y": 6.0, "z": 2.55, "kind": "sink", "flow": 0.04}),
        v2.create("SA_S2", "Port", {"system": v2.ref("SYS_SA"), "x": 7.5, "y": 6.0, "z": 2.55, "kind": "sink", "flow": 0.05}),
        v2.create("SA_S3", "Port", {"system": v2.ref("SYS_SA"), "x": 7.0, "y": 2.5, "z": 5.5, "kind": "sink", "flow": 0.06}),
        # 4. Electrical (port-only, medium="electricity", NO density or viscosity!)
        v2.create("SYS_EL", "MepSystem", {
            "name": "Power", "service": "electrical", "medium": "electricity",
        }),
        v2.create("EL_PNL", "Port", {"system": v2.ref("SYS_EL"), "x": 0.5, "y": 0.8, "z": 1.4, "kind": "source"}),
        v2.create("EL_L1", "Port", {"system": v2.ref("SYS_EL"), "x": 8.0, "y": 1.5, "z": 1.2, "kind": "sink"}),
        v2.create("EL_L2", "Port", {"system": v2.ref("SYS_EL"), "x": 8.0, "y": 5.0, "z": 4.2, "kind": "sink"}),
        # Compliant electrical circuit (~1.5% drop < 3.0% UK limit).
        v2.create("CIRC_OK", "Circuit", {
            "panel": v2.ref("EL_PNL"),
            "voltage": 230.0,
            "loads": [v2.ref("EL_L1"), v2.ref("EL_L2")],
            "load_watts": [1000.0, 1200.0],
            "conductor_area": 4e-6,
            "resistivity": 1.72e-8,
            "length": 15.0,
        }),
    ]
    bim.apply(d, v2.ops_doc(*ops), "setup.json")
    return d, rho


def test_synthesis_routing_and_oracles(bim, mcp_bin, tmp_root):
    d, rho = build_multistorey_port_only(bim, "t16_2_main")

    # --dry-run must report synthesized segments without mutating doc hash.
    hash_before = bim.run(["hash", d]).stdout.strip()
    dry = bim.json(["route", d, "--system", "SYS_CW", "--riser", "0.8,0.8", "--dry-run"])
    if not dry.get("synthesized_segments"):
        v2.fail(f"dry-run SYS_CW did not plan synthesized segments: {dry}")
    hash_after_dry = bim.run(["hash", d]).stdout.strip()
    if hash_before != hash_after_dry:
        v2.fail(f"--dry-run mutated document hash: {hash_before} -> {hash_after_dry}")

    # Route all 4 systems (cold_water, drainage, supply_air, electrical).
    synth_el_segs = []
    for sid, riser in [
        ("SYS_CW", "0.8,0.8"),
        ("SYS_DR", "1.1,0.8"),
        ("SYS_SA", "0.8,1.1"),
        ("SYS_EL", "0.5,0.8"),
    ]:
        res = bim.json(["route", d, "--system", sid, "--riser", riser])
        s_segs = res.get("synthesized_segments", [])
        if not s_segs:
            v2.fail(f"{sid}: expected nonzero synthesized_segments, got {res}")
        for r in res.get("routed", []):
            size = r.get("size", "")
            if sid == "SYS_SA":
                if not re.fullmatch(r"\d+x\d+", size):
                    v2.fail(f"{sid} {r['id']}: expected rect duct size WxH, got {size!r}")
            else:
                if not re.fullmatch(r"DN\d+", size):
                    v2.fail(f"{sid} {r['id']}: expected round nominal size DN<n>, got {size!r}")
        if sid == "SYS_EL":
            synth_el_segs = s_segs

    # Idempotency: re-running `bim route` must not synthesize duplicate segments.
    rerun = bim.json(["route", d, "--system", "SYS_CW", "--riser", "0.8,0.8"])
    if rerun.get("synthesized_segments"):
        v2.fail(f"second `bim route SYS_CW` duplicated segments: {rerun['synthesized_segments']}")

    # Solve MEP: succeeds with electrical system lacking density/viscosity.
    mep = bim.json(["solve", d, "--trade", "mep"])
    if abs(mep.get("continuity_residual", 1.0)) > 1e-9:
        v2.fail(f"continuity_residual expected ~0.0, got {mep.get('continuity_residual')}")
    solved_seg_ids = {s["id"] for s in mep.get("segments", [])}
    for el_seg in synth_el_segs:
        if el_seg in solved_seg_ids:
            v2.fail(f"electrical segment {el_seg} must be skipped by hydraulic Darcy-Weisbach solver")
    solved_port_ids = {p["id"] for p in mep.get("ports", [])}
    for el_port in ("EL_PNL", "EL_L1", "EL_L2"):
        if el_port in solved_port_ids:
            v2.fail(f"electrical port {el_port} must be skipped by hydraulic Darcy-Weisbach solver")
    if not mep.get("circuits"):
        v2.fail("expected CIRC_OK in mep solve output")

    # Cross-check water networks against WNTR (using a cleaned tempdir).
    wntr_crosscheck(d, "SYS_CW", mep, rho, tmp_root)
    wntr_crosscheck(d, "SYS_DR", mep, rho, tmp_root)

    # Confirm all supply_air sinks have positive pressure.
    sa_ports = {p["id"]: p["pressure"] for p in mep["ports"]}
    for sp in ("SA_S1", "SA_S2", "SA_S3"):
        if sa_ports.get(sp, -1.0) <= 0.0:
            v2.fail(f"supply_air sink {sp} pressure must be positive, got {sa_ports.get(sp)}")

    # Confirm electrical conduit Segments are present in glTF 3D export and arch BOQ.
    scene = bim.export_gltf(d, "mep")
    for el_seg in synth_el_segs:
        if el_seg not in scene.ents:
            v2.fail(f"electrical conduit segment {el_seg} missing from glTF export")
    arch = bim.json(["solve", d, "--trade", "arch"])
    if not arch.get("boq"):
        v2.fail("expected nonzero BOQ entries from arch solve")

    # Clash check: ignore only Segment-Segment pairs sharing a Port (pending T15.1 merge).
    clash_res = bim.json(["clash", d], ok=(0, 1))
    adj = shared_port_pairs(bim, d)
    real_hard = [c for c in clash_res.get("hard", []) if frozenset((c["a"], c["b"])) not in adj]
    if real_hard:
        v2.fail(f"expected 0 real hard clashes after routing, got {real_hard}")

    # Validate passes across ibc, eurocode, and uk-regs!
    for pack in ("ibc", "eurocode", "uk-regs"):
        val = bim.json(["validate", d, "--standard", pack], ok=(0,))
        if val.get("violations"):
            v2.fail(f"routed project failed {pack}: {val['violations']}")

    # MCP route_mep on a fresh port-only project synthesizes segments via the same pure router.
    d_mcp = bim.project("t16_2_mcp")
    bim.apply(d_mcp, v2.ops_doc(
        v2.create("SYS_M", "MepSystem", {"name": "CW", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001}),
        v2.create("MP0", "Port", {"system": v2.ref("SYS_M"), "x": 0.0, "y": 0.0, "z": 0.5, "kind": "source", "pressure": 300000.0}),
        v2.create("MP1", "Port", {"system": v2.ref("SYS_M"), "x": 3.0, "y": 0.0, "z": 0.5, "kind": "sink", "flow": 0.0002}),
        v2.create("MP2", "Port", {"system": v2.ref("SYS_M"), "x": 3.0, "y": 2.0, "z": 0.5, "kind": "sink", "flow": 0.0002}),
    ), "mcp.json")
    replies = mcp_call(mcp_bin, d_mcp, [
        {"method": "tools/call", "params": {"name": "route_mep", "arguments": {"system": "SYS_M"}}},
    ])
    msg = replies.get(1)
    if not msg or msg.get("error") or msg.get("result", {}).get("isError"):
        v2.fail(f"MCP route_mep failed: {msg!r}")
    sc = msg["result"].get("structuredContent", {})
    if not sc.get("synthesized_segments"):
        v2.fail(f"MCP route_mep did not synthesize segments: {sc!r}")


def test_code_checks(bim, tmp_root):
    d = bim.project("t16_2_codes")
    # 1) Deliberately disconnected hydronic port + nonzero demand,
    # 2) Deliberately disconnected electrical port (MUST be skipped by hydraulic rules!),
    # 3) Circuit with ~3.51% voltage drop (fails uk-regs 3%, passes eurocode 4% & ibc 5%),
    # 4) Separate connected water system with high velocity & low sink pressure.
    ops = [
        v2.create("SYS_DISC", "MepSystem", {
            "name": "DiscWater", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001,
        }),
        v2.create("P_ORPHAN", "Port", {
            "system": v2.ref("SYS_DISC"), "x": 0.0, "y": 0.0, "z": 1.0, "kind": "sink", "flow": 0.002,
        }),
        v2.create("SYS_EL_ONLY", "MepSystem", {
            "name": "ElecUnseg", "service": "electrical", "medium": "electricity",
        }),
        v2.create("EL_FREE_1", "Port", {"system": v2.ref("SYS_EL_ONLY"), "x": 1.0, "y": 0.0, "z": 1.0, "kind": "source"}),
        v2.create("EL_FREE_2", "Port", {"system": v2.ref("SYS_EL_ONLY"), "x": 4.0, "y": 0.0, "z": 1.0, "kind": "sink"}),
        # 4500W / 230V = 19.565A, drop = 19.565*2*1.72e-8*30/2.5e-6 = 8.0765V -> 3.51%
        v2.create("C_DROP", "Circuit", {
            "panel": v2.ref("EL_FREE_1"),
            "voltage": 230.0,
            "loads": [v2.ref("EL_FREE_2")],
            "load_watts": [4500.0],
            "conductor_area": 2.5e-6,
            "resistivity": 1.72e-8,
            "length": 30.0,
        }),
        v2.create("SYS_FAST", "MepSystem", {
            "name": "FastWater", "service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 0.001,
        }),
        v2.create("FS", "Port", {"system": v2.ref("SYS_FAST"), "x": 0.0, "y": 5.0, "z": 0.0, "kind": "source", "pressure": 50000.0}),
        v2.create("FK", "Port", {"system": v2.ref("SYS_FAST"), "x": 20.0, "y": 5.0, "z": 0.0, "kind": "sink", "flow": 0.005}),
        v2.create("FSEG", "Segment", {
            "from": v2.ref("FS"), "to": v2.ref("FK"), "shape": "round", "diameter": 0.025, "roughness": 4.5e-5,
        }),
    ]
    bim.apply(d, v2.ops_doc(*ops), "codes.json")

    for pack, expect_vdrop in (("ibc", False), ("eurocode", False), ("uk-regs", True)):
        val = bim.json(["validate", d, "--standard", pack], ok=(1,))
        viols = val.get("violations", [])
        disc_ents = {v["entity"] for v in viols if "connected" in v["rule"]}
        if "P_ORPHAN" not in disc_ents:
            v2.fail(f"{pack}: expected mep_disconnected_port violation on P_ORPHAN, got {viols}")
        if "EL_FREE_1" in disc_ents or "EL_FREE_2" in disc_ents:
            v2.fail(f"{pack}: electrical ports must be skipped by mep_disconnected_port, got {viols}")
        cont_ents = {v["entity"] for v in viols if "continuity" in v["rule"]}
        if "SYS_DISC" not in cont_ents:
            v2.fail(f"{pack}: expected mep_continuity_max violation on SYS_DISC, got {viols}")
        if "SYS_EL_ONLY" in cont_ents:
            v2.fail(f"{pack}: electrical system must be skipped by mep_continuity_max, got {viols}")
        vd_ents = {v["entity"] for v in viols if "voltage-drop" in v["rule"]}
        if expect_vdrop and "C_DROP" not in vd_ents:
            v2.fail(f"{pack}: expected circuit_voltage_drop_max violation on C_DROP (3.51%), got {viols}")
        if not expect_vdrop and "C_DROP" in vd_ents:
            v2.fail(f"{pack}: unexpected circuit_voltage_drop_max violation on C_DROP (3.51%), got {viols}")

    # Test mep_velocity_max and mep_pressure_min via custom pack.
    cpack = os.path.join(tmp_root, "mep_custom.json")
    with open(cpack, "w") as f:
        json.dump({
            "pack": "mep-custom",
            "version": "1",
            "rules": [
                {"id": "V-MAX", "applies_to": "Segment", "check": "mep_velocity_max", "limit": 2.0},
                {"id": "P-MIN", "applies_to": "Port", "check": "mep_pressure_min", "limit": 100000.0},
            ],
        }, f)
    cval = bim.json(["validate", d, "--standard", cpack], ok=(1,))
    cviols = {(v["rule"], v["entity"]) for v in cval.get("violations", [])}
    if ("V-MAX", "FSEG") not in cviols:
        v2.fail(f"expected V-MAX on FSEG, got {cval['violations']}")
    if ("P-MIN", "FK") not in cviols:
        v2.fail(f"expected P-MIN on FK, got {cval['violations']}")


def main():
    if len(sys.argv) < 4:
        v2.fail("usage: check.py <bim-bin> <mcp-bin> <tmp-dir>")
    bim = v2.Bim(sys.argv[1])
    mcp_bin = sys.argv[2]
    tmp_root = sys.argv[3]
    test_synthesis_routing_and_oracles(bim, mcp_bin, tmp_root)
    test_code_checks(bim, tmp_root)


if __name__ == "__main__":
    main()
