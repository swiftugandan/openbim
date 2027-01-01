"""T10.3 oracle: binary GLB & PBR glTF hierarchy exporter + Khronos gltf-validator. Usage: python -I check_gltf.py <bim>"""
import atexit
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import Bim, create, ref, ops_doc  # noqa: E402

BIM = sys.argv[1]
TMP = tempfile.mkdtemp(prefix="judge-t103-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def validate_gltf(path):
    validator = os.path.join(".oracles", "node", "node_modules", "gltf-validator", "bin", "gltf-validator")
    if os.path.exists(validator):
        cmd = [validator, path]
    else:
        script = (
            f"const fs=require('fs');"
            f"const v=require('./.oracles/node/node_modules/gltf-validator');"
            f"const d=fs.readFileSync({path!r});"
            f"v.validateBytes(new Uint8Array(d)).then(r=>{{"
            f"const errs=r.issues.numErrors||0;"
            f"if(errs>0){{console.error(JSON.stringify(r.issues.messages.filter(m=>m.severity===0)));process.exit(1);}}"
            f"}}).catch(e=>{{console.error(e);process.exit(1);}});"
        )
        cmd = ["node", "-e", script]
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        fail(f"gltf-validator failed on {os.path.basename(path)}: {(res.stderr or res.stdout)[:500]}")


def parse_glb_json(glb_path):
    with open(glb_path, "rb") as f:
        data = f.read()
    if len(data) < 20:
        fail(f"GLB too short ({len(data)} bytes)")
    magic, version, length = struct.unpack_from("<4sII", data, 0)
    if magic != b"glTF":
        fail(f"GLB magic is {magic!r}, want b'glTF'")
    if version != 2:
        fail(f"GLB version is {version}, want 2")
    if length != len(data):
        fail(f"GLB header length {length} != file size {len(data)}")
    chunk_len, chunk_type = struct.unpack_from("<I4s", data, 12)
    if chunk_type != b"JSON":
        fail(f"GLB first chunk type is {chunk_type!r}, want b'JSON'")
    return json.loads(data[20 : 20 + chunk_len].decode("utf-8"))


def check_hierarchy_and_materials(g, label):
    mats = g.get("materials", [])
    if not mats:
        fail(f"{label}: missing materials")
    has_pbr = any("pbrMetallicRoughness" in m for m in mats)
    if not has_pbr:
        fail(f"{label}: no material has pbrMetallicRoughness")
    has_trans = any(
        (m.get("extensions") or {}).get("KHR_materials_transmission", {}).get("transmissionFactor", 0.0) > 0.5
        for m in mats
    )
    if not has_trans:
        fail(f"{label}: no glass material with KHR_materials_transmission > 0.5")

    nodes = g.get("nodes", [])
    if not nodes:
        fail(f"{label}: missing nodes")

    # Check extras.id / extras.kind and multi-material primitive split on window/curtainwall
    by_id = {}
    for n in nodes:
        ex = n.get("extras") or {}
        if "id" in ex:
            by_id[ex["id"]] = n
            if "kind" not in ex:
                fail(f"{label}: node extras.id={ex['id']!r} missing extras.kind")

    for eid in ("W1", "WIN1", "CW1"):
        if eid not in by_id:
            fail(f"{label}: missing node with extras.id == {eid!r} (have {sorted(by_id)})")

    for multi_id in ("WIN1", "CW1"):
        mi = by_id[multi_id].get("mesh")
        if mi is None:
            fail(f"{label}: {multi_id} node has no mesh")
        prims = g["meshes"][mi].get("primitives", [])
        if len(prims) < 2:
            fail(f"{label}: {multi_id} should be split into >= 2 material primitives, got {len(prims)}")

    # Hierarchy check: Site -> Building -> Level -> Element
    def has_descendant_named(node_idx, predicate):
        node = nodes[node_idx]
        if predicate(node):
            return True
        return any(has_descendant_named(c, predicate) for c in node.get("children", []))

    roots = g["scenes"][g.get("scene", 0)]["nodes"]
    site_nodes = [i for i in roots if "site" in (nodes[i].get("name") or "").lower()
                  or (nodes[i].get("extras") or {}).get("kind") == "Site"]
    if not site_nodes:
        fail(f"{label}: root scene nodes missing Site node")
    found_level = any(
        has_descendant_named(
            si,
            lambda n: "level" in (n.get("name") or "").lower() or (n.get("extras") or {}).get("kind") == "Level",
        )
        for si in site_nodes
    )
    if not found_level:
        fail(f"{label}: Site hierarchy missing Level node")


def main():
    b = Bim(BIM)
    d = b.project("p103")
    b.apply(d, ops_doc(
        create("S0", "Site", {"name": "TestSite"}),
        create("L0", "Level", {"elevation": 0.0}),
        create("M_WALL", "Material", {"name": "conc", "base_color": "#b0b0b0", "roughness": 0.8}),
        create("M_FRM", "Material", {"name": "frame", "base_color": "#222222", "roughness": 0.35, "metallic": 0.6}),
        create("M_GLS", "Material", {"name": "glass", "base_color": "#a8d8ff", "roughness": 0.05, "transmission": 0.85}),
        create("WT1", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M_WALL")]}),
        create("W1", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3.0, "type": ref("WT1")}),
        create("WIN1", "Opening", {
            "host": ref("W1"), "kind": "window", "offset": 2.0, "sill": 0.9, "width": 1.5, "height": 1.2,
            "frame_width": 0.06, "frame_depth": 0.1, "mullions_x": 1, "mullions_y": 0,
            "frame_material": ref("M_FRM"), "glass_material": ref("M_GLS"),
        }),
        create("CW1", "CurtainWall", {
            "level": ref("L0"), "x1": 0, "y1": 4, "x2": 3, "y2": 4, "height": 3.0,
            "u_spacing": 1.5, "v_spacing": 1.5, "mullion_width": 0.05, "mullion_depth": 0.1,
            "panel_thickness": 0.02, "mullion_material": ref("M_FRM"), "glass_material": ref("M_GLS"),
        }),
    ))

    glb_path = os.path.join(TMP, "model.glb")
    gltf_path = os.path.join(TMP, "model.gltf")
    b.run(["export", d, "--format", "glb", "--out", glb_path])
    b.run(["export", d, "--format", "gltf", "--out", gltf_path])

    g_glb = parse_glb_json(glb_path)
    with open(gltf_path) as f:
        g_gltf = json.load(f)

    validate_gltf(glb_path)
    validate_gltf(gltf_path)

    check_hierarchy_and_materials(g_glb, "glb")
    check_hierarchy_and_materials(g_gltf, "gltf")

    print("T10.3 glTF/GLB checks passed successfully")


if __name__ == "__main__":
    main()
