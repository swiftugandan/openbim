"""T21.0 end-to-end verification oracle for OpenBIM schema v4."""
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile

CORE_KINDS_55 = sorted([
    "AreaLoad", "AssemblyDefinition", "AssemblyInstance", "Beam", "Chimney", "Circuit", "Column",
    "ComponentDefinition", "ComponentInstance", "ConflictDiagnostic", "Constraint", "CurtainWall",
    "DesignOption", "DetailMarker", "Dimension", "Foundation", "Furniture", "GeometryDiagnostic",
    "GradingPad", "Grid", "Guide", "Issue", "Level", "LineLoad", "LoadCombination", "Material",
    "MepSystem", "ModelLink", "Opening", "Panelboard", "Phase", "Point", "PointLoad", "Port",
    "Product", "Railing", "Ramp", "Roof", "RoofOpening", "RoofPlane", "Scene", "ScheduleTask",
    "SectionMarker", "Segment", "Shape", "Site", "Slab", "SlabOpening", "Space", "Stair",
    "StairFlight", "StairLanding", "Support", "Wall", "WallType",
])

MATERIAL_ONLY_PROPS = [
    "E", "G", "acoustic_rw", "base_color", "bearing_capacity", "color", "colour", "conductivity",
    "cost_rate", "cut_color", "density", "embodied_carbon", "fc", "fy", "hatch_pattern",
    "join_priority", "metallic", "roughness", "shgc", "solar_absorptance", "texture",
    "texture_scale", "transmission",
]


def fail(msg):
    print(f"FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def run_bim(bim, args, ok=(0,), stdin=None):
    r = subprocess.run([bim, *args], input=stdin, capture_output=True, text=True, timeout=60)
    if r.returncode not in ok:
        fail(f"bim {' '.join(args)} exited {r.returncode} (want {ok})\nstdout: {r.stdout}\nstderr: {r.stderr}")
    return r


def run_mcp(mcp, proj, requests):
    payload = "\n".join(json.dumps(r) for r in requests) + "\n"
    r = subprocess.run([mcp, proj], input=payload, capture_output=True, text=True, timeout=60)
    if r.returncode != 0:
        fail(f"bim-mcp exited {r.returncode}: {r.stderr}")
    return [json.loads(line) for line in r.stdout.splitlines() if line.strip()]


def ref(eid):
    return {"ref": eid}


def create(eid, kind, props=None):
    op = {"op": "create", "id": eid, "kind": kind}
    if props is not None:
        op["props"] = props
    return op


def apply_ops(bim, proj, ops, schema=4, ok=(0,), tmp=None, name="ops.json"):
    path = os.path.join(tmp, name)
    with open(path, "w") as f:
        json.dump({"schema": schema, "ops": ops}, f)
    return run_bim(bim, ["apply", proj, path], ok=ok)


def main():
    bim, mcp, root = sys.argv[1], sys.argv[2], sys.argv[3]
    tmp = tempfile.mkdtemp(prefix="judge-t21-0-")
    try:
        # 1. Init & reject schema 1, 2, 3, 5 + accept schema 4 (_schema == 4)
        p = os.path.join(tmp, "proj")
        run_bim(bim, ["init", p])
        h0 = run_bim(bim, ["hash", p]).stdout.strip()
        for bad_schema in (1, 2, 3, 5):
            apply_ops(bim, p, [create("L0", "Level", {"elevation": 0.0})], schema=bad_schema, ok=(2,), tmp=tmp, name=f"bad_s{bad_schema}.json")
            if run_bim(bim, ["hash", p]).stdout.strip() != h0:
                fail(f"schema {bad_schema} modified project hash")

        # 2. Sketch command schema 4 vs rejected 1/2/3
        for bad_sk in (1, 2, 3):
            sp = os.path.join(tmp, f"sk{bad_sk}.json")
            with open(sp, "w") as f:
                json.dump({"schema": bad_sk, "commands": []}, f)
            run_bim(bim, ["sketch", p, sp], ok=(2,))
            if run_bim(bim, ["hash", p]).stdout.strip() != h0:
                fail(f"sketch schema {bad_sk} modified project hash")
        sp4 = os.path.join(tmp, "sk4.json")
        with open(sp4, "w") as f:
            json.dump({"schema": 4, "commands": [{"op": "rect", "shape": "SH_OK", "corner": [0, 0, 0], "u": [1, 0, 0], "v": [0, 1, 0]}]}, f)
        run_bim(bim, ["sketch", p, sp4])
        if json.loads(run_bim(bim, ["show", p, "SH_OK", "--json"]).stdout)["props"]["_schema"] != 4:
            fail("sketch Shape missing _schema == 4")

        # 3. 55 core kinds sorted & reserved packages
        pl = json.loads(run_bim(bim, ["plugin", "list", p, "--json"]).stdout)
        got = sorted(pl.get("core_kinds", []))
        if got != CORE_KINDS_55:
            fail(f"core_kinds mismatch: missing={sorted(set(CORE_KINDS_55)-set(got))} extra={sorted(set(got)-set(CORE_KINDS_55))}")
        for reserved in ("energy", "carbon", "cost_schedule"):
            rproj = os.path.join(tmp, f"res-{reserved}")
            run_bim(bim, ["init", rproj])
            pkg_dir = os.path.join(rproj, "plugins", reserved)
            os.makedirs(pkg_dir)
            with open(os.path.join(pkg_dir, "trade.json"), "w") as f:
                json.dump({"package": reserved, "version": "0.1.0", "abi": "openbim:trade@0.1.0", "kinds": {}}, f)
            run_bim(bim, ["hash", rproj], ok=(2,))

        # 4. Install extension package and apply valid base model (including all 10 new kinds)
        pkg_dir = os.path.join(p, "plugins", "fire")
        os.makedirs(pkg_dir)
        with open(os.path.join(pkg_dir, "trade.json"), "w") as f:
            json.dump({
                "package": "fire",
                "version": "0.1.0",
                "abi": "openbim:trade@0.1.0",
                "kinds": {"fire:Sensor": {"props": {"level": "ref", "temp": "num"}}},
            }, f)

        base_ops = [
            create("SITE", "Site", {"name": "Plot", "earth_depth": 1.0, "display_units": "mm"}),
            create("L0", "Level", {"elevation": 0.0, "name": "Ground"}),
            create("L1", "Level", {"elevation": 3.0, "name": "First"}),
            create("M1", "Material", {"name": "brick", "base_color": "#a84632", "density": 1800, "join_priority": 750}),
            create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M1")], "layer_role": ["core"]}),
            create("PH1", "Phase", {"name": "Existing", "order": 0}),
            create("DO1", "DesignOption", {"name": "Scheme A", "set": "Massing", "is_primary": True}),
            create("T1", "ScheduleTask", {"wbs": "1.1", "name": "Walls", "start_day": 0, "duration_days": 10}),
            create("W1", "Wall", {"level": ref("L0"), "type": ref("WT"), "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 3.0,
                                  "phase_created": ref("PH1"), "design_option": ref("DO1"), "wbs_task": ref("T1")}),
            create("GP1", "GradingPad", {"site": ref("SITE"), "elevation": -0.2, "boundary": [0, 0, 5, 0, 5, 5, 0, 5], "batter_slope": 2.0}),
            create("ML1", "ModelLink", {"path": "sub.bim", "discipline": "struct", "active": False}),
            create("AD1", "AssemblyDefinition", {"name": "Unit A", "members": [ref("W1")]}),
            create("AI1", "AssemblyInstance", {"definition": ref("AD1"), "level": ref("L0"), "transform": [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1]}),
            create("DM1", "DetailMarker", {"label": "D1", "view": "plan:L0@1.2", "x": 1, "y": 1, "w": 1, "h": 1}),
            create("ES", "MepSystem", {"name": "Power", "service": "electrical", "medium": "electricity"}),
            create("PB", "Panelboard", {"system": ref("ES"), "level": ref("L0"), "x": 0, "y": 0, "z": 1.5, "voltage": 230, "max_amps": 100, "phases": 1}),
            create("PL1", "Port", {"system": ref("ES"), "x": 1, "y": 0, "z": 1.0, "kind": "sink"}),
            create("C1", "Circuit", {"panel": ref("PB"), "voltage": 230, "loads": [ref("PL1")], "load_watts": [1000],
                                     "conductor_area": 2.5e-6, "resistivity": 1.72e-8, "length": 10}),
            create("R1", "Roof", {"level": ref("L1")}),
            create("RP1", "RoofPlane", {"roof": ref("R1"), "boundary": [0, 0, 5, 0, 5, 4, 0, 4], "slope": 0.4, "angle": 0, "thickness": 0.2, "eave_elevation": 0.0}),
            create("PROD1", "Product", {"catalog": "acme", "catalog_version": "1", "sku": "D1", "category": "door",
                                        "name": "Door", "manufacturer": "Acme", "material": ref("M1"),
                                        "fire_rating": "FD30", "u_value": 1.2, "self_closing": True, "size": [0.9, 0.05, 2.1]}),
            create("FS1", "fire:Sensor", {"level": ref("L0"), "temp": 21.5}),
        ]
        apply_ops(bim, p, base_ops, tmp=tmp, name="base.json")

        # 5. Stdin `-` support (JSON ops and line ops)
        run_bim(bim, ["apply", p, "-"], stdin=json.dumps({"schema": 4, "ops": [create("L2", "Level", {"elevation": 6.0})]}))
        run_bim(bim, ["apply", p, "-"], stdin="create L3 Level\nset L3 elevation num 9.0\n")
        run_bim(bim, ["apply", p, "-"], stdin=json.dumps({"schema": 3, "ops": [create("L4", "Level", {"elevation": 12.0})]}), ok=(2,))
        if json.loads(run_bim(bim, ["show", p, "L3", "--json"]).stdout)["props"]["elevation"] != 9.0:
            fail("stdin line ops failed")

        # 6. Strict rejections (exit 2, atomic hash preserved)
        h_valid = run_bim(bim, ["hash", p]).stdout.strip()
        bad_cases = [
            ("unknown kind", [create("X", "Bogus")]),
            ("lowercase kind", [create("X", "wall")]),
            ("unknown prop on closed core kind", [create("X", "Wall", {"level": ref("L0"), "hieght": 3.0})]),
            ("unknown prop after valid op (atomicity)", [create("OK_ATOMIC", "Level", {"elevation": 99}), {"op": "set", "id": "W1", "key": "nope", "value": 1}]),
            ("removed RoofPlane.base", [create("RP_BAD", "RoofPlane", {"roof": ref("R1"), "boundary": [0,0,1,0,1,1,0,1], "slope": 0, "angle": 0, "thickness": 0.2, "base": 1.0})]),
            ("removed Slab.auto_voids", [create("S_BAD", "Slab", {"level": ref("L0"), "boundary": [0,0,1,0,1,1,0,1], "thickness": 0.2, "auto_voids": True})]),
            ("removed RoofPlane.auto_voids", [create("RP_BAD2", "RoofPlane", {"roof": ref("R1"), "boundary": [0,0,1,0,1,1,0,1], "slope": 0, "angle": 0, "thickness": 0.2, "auto_voids": False})]),
            ("missing WallType.layer_role", [create("WT_BAD", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M1")]})]),
            ("mismatched WallType.layer_role len", [create("WT_BAD2", "WallType", {"layer_thickness": [0.1, 0.1], "layer_material": [ref("M1"), ref("M1")], "layer_role": ["core"]})]),
            ("invalid WallType.layer_role enum", [create("WT_BAD3", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M1")], "layer_role": ["outer"]})]),
            ("Circuit.panel pointing to Port", [create("C_BAD", "Circuit", {"panel": ref("PL1"), "voltage": 230, "loads": [ref("PL1")], "load_watts": [100], "conductor_area": 1e-6, "resistivity": 1e-8, "length": 1})]),
            ("Circuit.panel pointing to Wall", [create("C_BAD2", "Circuit", {"panel": ref("W1"), "voltage": 230, "loads": [ref("PL1")], "load_watts": [100], "conductor_area": 1e-6, "resistivity": 1e-8, "length": 1})]),
            ("RoofPlane eave + ridge mutually exclusive", [create("RP_BAD3", "RoofPlane", {"roof": ref("R1"), "boundary": [0,0,1,0,1,1,0,1], "slope": 0.3, "angle": 0, "thickness": 0.2, "eave_elevation": 0.0, "ridge_elevation": 2.0})]),
            ("kernel-only ConflictDiagnostic", [create("CD_BAD", "ConflictDiagnostic", {"entity": ref("W1"), "key": "level", "reason": "dangling"})]),
            ("kernel-only GeometryDiagnostic", [create("GD_BAD", "GeometryDiagnostic", {"entity": ref("W1"), "code": "x", "message": "m"})]),
            ("mismatched type num->text", [{"op": "set", "id": "W1", "key": "height", "value": "tall"}]),
            ("mismatched type bool->text", [{"op": "set", "id": "R1", "key": "gutter", "value": "yes"}]),
            ("out-of-range negative height", [{"op": "set", "id": "W1", "key": "height", "value": -1.0}]),
            ("out-of-range roughness > 1", [{"op": "set", "id": "M1", "key": "roughness", "value": 1.5}]),
            ("out-of-range latitude > 90", [{"op": "set", "id": "SITE", "key": "latitude", "value": 95.0}]),
            ("out-of-range Scene fov >= PI", [create("SC_BAD", "Scene", {"name": "s", "eye": [0,0,1], "target": [1,0,1], "fov": 4.0})]),
            ("invalid enum display_units", [{"op": "set", "id": "SITE", "key": "display_units", "value": "cm"}]),
            ("invalid enum Panelboard phases", [{"op": "set", "id": "PB", "key": "phases", "value": 2}]),
            ("invalid enum MepSystem service", [{"op": "set", "id": "ES", "key": "service", "value": "gas"}]),
            ("invalid Product bag Ref", [{"op": "set", "id": "PROD1", "key": "extra_ref", "value": ref("L0")}]),
            ("invalid Product bag List[Text]", [{"op": "set", "id": "PROD1", "key": "tags", "value": ["a", "b"]}]),
            ("material-only prop colour on Product", [{"op": "set", "id": "PROD1", "key": "colour", "value": "#ff0000"}]),
            ("material-only prop roughness on Product", [{"op": "set", "id": "PROD1", "key": "roughness", "value": 0.5}]),
            ("extension unknown prop", [{"op": "set", "id": "FS1", "key": "unknown", "value": 1}]),
            ("extension wrong type", [{"op": "set", "id": "FS1", "key": "temp", "value": "hot"}]),
            ("non-finite JSON literal rejected", '{"schema":4,"ops":[{"op":"set","id":"W1","key":"height","value":1e999}]}'),
            ("delete bad mode", [{"op": "delete", "id": "L3", "mode": "explode"}]),
            ("delete rebind missing rebind_to", [{"op": "delete", "id": "L3", "mode": "rebind"}]),
            ("delete rebind to self", [{"op": "delete", "id": "L3", "mode": "rebind", "rebind_to": "L3"}]),
            ("delete rebind wrong kind", [{"op": "delete", "id": "PB", "mode": "rebind", "rebind_to": "W1"}]),
        ]
        for label, payload in bad_cases:
            bad_path = os.path.join(tmp, "bad.json")
            with open(bad_path, "w") as f:
                if isinstance(payload, str):
                    f.write(payload)
                else:
                    json.dump({"schema": 4, "ops": payload}, f)
            run_bim(bim, ["apply", p, bad_path], ok=(2,))
            if run_bim(bim, ["hash", p]).stdout.strip() != h_valid:
                fail(f"rejected case '{label}' mutated project hash")

        # 7. Clean model diagnostics == [] and tx_id grouped in bim.sqlite
        diag_clean = json.loads(run_bim(bim, ["diagnostics", p, "--json"], ok=(0,)).stdout)
        if diag_clean != {"diagnostics": []}:
            fail(f"expected clean diagnostics, got {diag_clean}")
        con = sqlite3.connect(os.path.join(p, "bim.sqlite"))
        cols = [r[1] for r in con.execute("PRAGMA table_info(oplog)").fetchall()]
        if "tx_id" not in cols:
            fail(f"oplog missing tx_id column: {cols}")
        tx_rows = con.execute("SELECT tx_id, kind FROM tx_groups ORDER BY tx_id").fetchall()
        con.close()
        if len(tx_rows) < 3:
            fail(f"expected >= 3 tx_groups, got {tx_rows}")

        # 8. CRDT-safe delete modes (dangle / rebind / cascade)
        dp = os.path.join(tmp, "del")
        run_bim(bim, ["init", dp])
        apply_ops(bim, dp, [
            create("LA", "Level", {"elevation": 0.0}),
            create("LB", "Level", {"elevation": 3.0}),
            create("M", "Material", {"name": "conc"}),
            create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M")], "layer_role": ["core"]}),
            create("W", "Wall", {"level": ref("LA"), "type": ref("WT"), "x1": 0, "y1": 0, "x2": 4, "y2": 0, "height": 3.0}),
            create("D", "Opening", {"host": ref("W"), "kind": "door", "offset": 1.0, "sill": 0.0, "width": 0.9, "height": 2.1}),
            create("ISS", "Issue", {"title": "check", "status": "open", "entities": [ref("LA"), ref("W")]}),
        ], tmp=tmp, name="del_init.json")
        # rebind LA -> LB
        apply_ops(bim, dp, [{"op": "delete", "id": "LA", "mode": "rebind", "rebind_to": "LB"}], tmp=tmp, name="del_rebind.json")
        if json.loads(run_bim(bim, ["show", dp, "W", "--json"]).stdout)["props"]["level"] != ref("LB"):
            fail("rebind did not rewrite W.level to LB")
        if json.loads(run_bim(bim, ["show", dp, "ISS", "--json"]).stdout)["props"]["entities"] != [ref("LB"), ref("W")]:
            fail("rebind did not rewrite ISS.entities list ref")
        # cascade LB -> deletes W, D, ISS, LB
        apply_ops(bim, dp, [{"op": "delete", "id": "LB", "mode": "cascade"}], tmp=tmp, name="del_cascade.json")
        live = json.loads(run_bim(bim, ["list", dp, "--json"]).stdout)
        live_ids = {e["id"] for e in live["entities"]}
        for gone in ("LA", "LB", "W", "D", "ISS"):
            if gone in live_ids:
                fail(f"cascade delete left {gone} alive: {live_ids}")
        oplog_text = open(os.path.join(dp, "doc.oplog")).read()
        if '"mode"' in oplog_text or '"rebind_to"' in oplog_text:
            fail("delete mode leaked into doc.oplog!")

        # 9. GeometryDiagnostic emitted for degenerate/invalid entities + MCP tool/resource
        gp = os.path.join(tmp, "geom")
        run_bim(bim, ["init", gp])
        apply_ops(bim, gp, [
            create("L0", "Level", {"elevation": 0.0}),
            create("M", "Material", {"name": "c"}),
            create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M")], "layer_role": ["core"]}),
            create("W_ZERO", "Wall", {"level": ref("L0"), "type": ref("WT"), "x1": 1, "y1": 1, "x2": 1, "y2": 1, "height": 3.0}),
            create("W_OK", "Wall", {"level": ref("L0"), "type": ref("WT"), "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 2.5}),
            create("OP_TALL", "Opening", {"host": ref("W_OK"), "kind": "door", "offset": 1.0, "sill": 0.0, "width": 0.9, "height": 3.0}),
            create("S_BAD", "Slab", {"level": ref("L0"), "boundary": [0, 0, 1, 0, 2, 0], "thickness": 0.2}),
            create("R_DANGLING", "RoofPlane", {"roof": ref("NO_ROOF"), "boundary": [0, 0, 2, 0, 2, 2, 0, 2], "slope": 0.3, "angle": 0, "thickness": 0.2}),
        ], tmp=tmp, name="geom.json")
        d_json = json.loads(run_bim(bim, ["diagnostics", gp, "--json"], ok=(1,)).stdout)
        codes = {(d["entity"], d["code"]) for d in d_json["diagnostics"]}
        for want in [
            ("W_ZERO", "geom.degenerate_wall"),
            ("OP_TALL", "geom.opening_exceeds_wall"),
            ("S_BAD", "geom.degenerate_boundary"),
            ("R_DANGLING", "geom.dangling_ref"),
        ]:
            if want not in codes:
                fail(f"missing expected diagnostic {want}, got {sorted(codes)}")
        v_json = json.loads(run_bim(bim, ["validate", gp, "--json"], ok=(1,)).stdout)
        if v_json.get("geometry_diagnostics") != d_json["diagnostics"]:
            fail("validate geometry_diagnostics != diagnostics output")
        resps = run_mcp(mcp, gp, [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t21", "version": "0"}}},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "geometry_diagnostics", "arguments": {}}},
            {"jsonrpc": "2.0", "id": 3, "method": "resources/read", "params": {"uri": "bim://doc/diagnostics"}},
            {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "propose_transaction", "arguments": {"ops": [create("GD", "GeometryDiagnostic", {"entity": ref("W_OK"), "code": "x", "message": "m"})]}}},
        ])
        by_id = {r["id"]: r for r in resps}
        if by_id[2]["result"]["structuredContent"] != d_json:
            fail(f"MCP geometry_diagnostics mismatch: {by_id[2]}")
        if json.loads(by_id[3]["result"]["contents"][0]["text"]) != d_json:
            fail(f"MCP bim://doc/diagnostics mismatch: {by_id[3]}")
        if by_id[4]["result"]["structuredContent"].get("valid") is not False:
            fail(f"MCP accepted GeometryDiagnostic authoring: {by_id[4]}")

        # 10. Catalog material separation check
        cp = os.path.join(tmp, "cat")
        run_bim(bim, ["init", cp])
        cdir = os.path.join(cp, "catalogs", "acme")
        os.makedirs(cdir)
        with open(os.path.join(cdir, "catalog.json"), "w") as f:
            json.dump({
                "catalog": "acme", "version": "1.0", "manufacturer": "Acme",
                "products": [{
                    "sku": "BRK-1", "category": "wall_finish", "name": "Brick",
                    "props": {"colour": "#aa3322", "roughness": 0.85, "texture": "brick", "texture_scale": 0.8,
                              "embodied_carbon": 0.24, "cost_rate": 45.0, "acoustic_rw": 52, "fire_rating": "A1"},
                }],
            }, f)
        run_bim(bim, ["catalog", "use", cp, "acme:BRK-1"])
        prod_props = json.loads(run_bim(bim, ["show", cp, "acme:BRK-1", "--json"]).stdout)["props"]
        mat_props = json.loads(run_bim(bim, ["show", cp, "acme:BRK-1:mat", "--json"]).stdout)["props"]
        if prod_props.get("material") != ref("acme:BRK-1:mat"):
            fail(f"Product missing material ref: {prod_props}")
        if prod_props.get("fire_rating") != "A1":
            fail(f"Product lost extension bag prop: {prod_props}")
        for mk in MATERIAL_ONLY_PROPS:
            if mk in prod_props:
                fail(f"material-only prop {mk} leaked onto Product entity: {prod_props}")
        for mk, mv in [("base_color", "#aa3322"), ("roughness", 0.85), ("texture", "brick"), ("embodied_carbon", 0.24), ("cost_rate", 45.0)]:
            if mat_props.get(mk) != mv:
                fail(f"Material missing {mk}={mv}: {mat_props}")

        # 11. Oakridge House v4 verification
        oak = os.path.join(root, "examples", "oakridge-house")
        lvl = json.loads(run_bim(bim, ["show", oak, "L0_GROUND", "--json"]).stdout)
        if lvl["props"].get("_schema") != 4:
            fail(f"Oakridge L0_GROUND _schema={lvl['props'].get('_schema')}, want 4")
        circ = json.loads(run_bim(bim, ["show", oak, "CIRC_GROUND", "--json"]).stdout)
        pb_id = circ["props"]["panel"]["ref"]
        if json.loads(run_bim(bim, ["show", oak, pb_id, "--json"]).stdout)["kind"] != "Panelboard":
            fail("Oakridge CIRC_GROUND.panel is not a Panelboard")
        oak_diag = json.loads(run_bim(bim, ["diagnostics", oak, "--json"], ok=(0,)).stdout)
        if oak_diag != {"diagnostics": []}:
            fail(f"Oakridge diagnostics not empty: {oak_diag}")
        for std in ("ibc", "eurocode", "uk-regs", "accessibility"):
            v = json.loads(run_bim(bim, ["validate", oak, "--standard", std, "--json"], ok=(0,)).stdout)
            if v["violations"] or v["dangling"] or v["conflicts"] or v["geometry_diagnostics"]:
                fail(f"Oakridge failed validate --standard {std}: {v}")

        print("T21.0 oracle checks passed")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
