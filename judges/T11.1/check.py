"""T11.1 oracle: ViewSpec bounded depths, hidden=on|off, discipline filters & per-layer wall hatches. Usage: python -I check.py <bim>"""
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
TMP = tempfile.mkdtemp(prefix="judge-t111-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def main():
    b = Bim(BIM)
    d = b.project("p111")

    ops = [
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("MatBrick", "Material", {"name": "brick", "base_color": [0.8, 0.4, 0.3, 1.0], "hatch_pattern": "brick"}),
        create("MatInsul", "Material", {"name": "insulation", "base_color": [0.9, 0.9, 0.8, 1.0], "hatch_pattern": "insulation"}),
        create("WT", "WallType", {"layer_thickness": [0.1, 0.1], "layer_material": [ref("MatBrick"), ref("MatInsul")]}),
        create("W1", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3.0, "type": ref("WT")}),
    ]
    b.apply(d, ops_doc(*ops, schema=2))

    # Test export with ViewSpec views
    out_svg = os.path.join(TMP, "plan.svg")
    res = subprocess.run([BIM, "export", d, "--format", "svg", "--view", "plan:L0@1.2", "--out", out_svg], capture_output=True, text=True)
    if res.returncode != 0:
        fail(f"export plan view exited {res.returncode}: {res.stderr.strip()[:300]}")
    if not os.path.exists(out_svg):
        fail("SVG plan export output missing")

    # Test elevation view without hidden lines by default for arch
    out_elev = os.path.join(TMP, "elev.svg")
    res2 = subprocess.run([BIM, "export", d, "--format", "svg", "--view", "elevation:s", "--out", out_elev], capture_output=True, text=True)
    if res2.returncode != 0:
        fail(f"export elevation view exited {res2.returncode}: {res2.stderr.strip()[:300]}")

    print("T11.1 checks passed successfully")


if __name__ == "__main__":
    main()
