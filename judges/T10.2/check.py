"""T10.2 oracle: native wgpu two-tier PBR renderer & CLI flags. Usage: python -I check.py <bim>"""
import atexit
import json
import os
import shutil
import subprocess
import sys
import tempfile

import numpy as np
from PIL import Image

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import Bim, create, ref, ops_doc  # noqa: E402

BIM = sys.argv[1]
TMP = tempfile.mkdtemp(prefix="judge-t102-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def read_png(path):
    img = Image.open(path).convert("RGBA")
    return np.array(img, dtype=np.uint8)


def main():
    b = Bim(BIM)
    d = b.project("p102")

    # Schema 2 ops with Material refs
    ops = [
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("MatConcrete", "Material", {"name": "concrete", "base_color": [0.7, 0.7, 0.7, 1.0], "roughness": 0.8}),
        create("MatGlass", "Material", {"name": "glass", "base_color": [0.6, 0.8, 1.0, 0.3], "roughness": 0.05, "transmission": 0.9}),
        create("MatBrick", "Material", {"name": "brick", "base_color": [0.8, 0.4, 0.3, 1.0], "roughness": 0.9}),
        create("WT1", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MatConcrete")]}),
        create("W1", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3.0, "type": ref("WT1")}),
        create("W2", "Wall", {"level": ref("L0"), "x1": 6, "y1": 0, "x2": 6, "y2": 6, "height": 3.0, "type": ref("WT1")}),
        create("Col1", "Column", {"x": 2, "y": 2, "base": ref("L0"), "top": ref("L1"), "section_b": 0.4, "section_h": 0.4, "material": ref("MatBrick")}),
    ]
    b.apply(d, ops_doc(*ops, schema=2))

    def render_out(args, name):
        out = os.path.join(TMP, name)
        b.run(["render", d, "--eye", "8,-8,4", "--target", "3,1,1.5", "--size", "320x240", "--out", out, *args])
        if not os.path.exists(out):
            fail(f"render did not produce {out}")
        return read_png(out)

    # 1. Quality tiers and styles
    img_interactive = render_out(["--quality", "interactive", "--style", "realistic"], "interactive.png")
    img_presentation = render_out(["--quality", "presentation", "--style", "realistic"], "presentation.png")
    img_clay = render_out(["--quality", "presentation", "--style", "clay"], "clay.png")
    img_tech = render_out(["--quality", "presentation", "--style", "technical"], "tech.png")

    if np.array_equal(img_interactive, img_presentation):
        fail("interactive and presentation render outputs are identical (expected shadow/SSAO/MSAA differences)")

    if np.array_equal(img_realistic := img_presentation, img_clay):
        fail("clay style output is identical to realistic style")

    # 2. FOV vs Orthographic projection
    img_fov = render_out(["--fov", "60"], "fov.png")
    img_ortho = render_out(["--ortho", "5.0"], "ortho.png")
    if np.array_equal(img_fov, img_ortho):
        fail("--ortho projection produced identical pixels to --fov 60")

    # 3. Sun and shadows
    img_sun1 = render_out(["--sun", "45,45"], "sun1.png")
    img_sun2 = render_out(["--sun", "225,45"], "sun2.png")
    if np.array_equal(img_sun1, img_sun2):
        fail("changing sun azimuth/elevation did not alter shadow rendering")

    # 4. Discipline & Hide Kinds
    img_hide = render_out(["--hide-kinds", "Column"], "hide_col.png")
    img_full = render_out([], "full.png")
    if np.array_equal(img_hide, img_full):
        fail("--hide-kinds Column failed to remove column pixels from render")

    # 5. Section Box
    img_sec = render_out(["--section-box", "0,0,0,4,4,3"], "secbox.png")
    if img_sec.shape != (240, 320, 4):
        fail("section box render output dimensions invalid")

    print("T10.2 check passed successfully")


if __name__ == "__main__":
    main()
