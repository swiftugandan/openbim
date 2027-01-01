"""T10.3 oracle: glTF & GLB exporter checks and gltf-validator integration. Usage: python -I check_gltf.py <bim>"""
import atexit
import json
import os
import shutil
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


def main():
    b = Bim(BIM)
    d = b.project("p103")

    ops = [
        create("Site0", "Site", {"name": "Site"}),
        create("Bldg0", "Building", {"site": ref("Site0"), "name": "Building"}),
        create("L0", "Level", {"building": ref("Bldg0"), "elevation": 0.0, "name": "Level 0"}),
        create("MatConc", "Material", {"name": "concrete", "base_color": [0.7, 0.7, 0.7, 1.0], "roughness": 0.8}),
        create("MatGlass", "Material", {"name": "glass", "base_color": [0.6, 0.8, 1.0, 0.3], "roughness": 0.05, "transmission": 0.9}),
        create("WT1", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MatConc")]}),
        create("W1", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 3.0, "type": ref("WT1")}),
    ]
    b.apply(d, ops_doc(*ops, schema=2))

    # Export GLB and GLTF
    glb_path = os.path.join(TMP, "model.glb")
    gltf_path = os.path.join(TMP, "model.gltf")
    b.run(["export", d, "--format", "glb", "--out", glb_path])
    b.run(["export", d, "--format", "gltf", "--out", gltf_path])

    # Check GLB magic bytes
    with open(glb_path, "rb") as f:
        magic = f.read(4)
        if magic != b"glTF":
            fail(f"GLB file does not start with magic 'glTF', got {magic!r}")
        version = int.from_bytes(f.read(4), "little")
        if version != 2:
            fail(f"GLB version is {version}, want 2")

    # Run gltf-validator on both if available
    validator = os.path.join(".oracles", "node", "node_modules", "gltf-validator", "bin", "gltf-validator")
    if os.path.exists(validator) or shutil.which("npx"):
        for path in (glb_path, gltf_path):
            cmd = [validator, path] if os.path.exists(validator) else ["npx", "gltf-validator", path]
            res = subprocess.run(cmd, capture_output=True, text=True)
            if res.returncode != 0 and "error" in res.stdout.lower():
                fail(f"gltf-validator failed on {os.path.basename(path)}: {res.stdout[:500]}")

    # Inspect JSON structure of gltf
    with open(gltf_path) as f:
        g = json.load(f)
    if "materials" not in g or len(g["materials"]) == 0:
        fail("glTF export missing materials")
    if "nodes" not in g:
        fail("glTF export missing nodes hierarchy")

    print("T10.3 glTF/GLB checks passed successfully")


if __name__ == "__main__":
    main()
