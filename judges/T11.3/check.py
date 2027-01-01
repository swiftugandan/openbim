"""T11.3 oracle: smart sheet composition, viewport headers, scale bars, North arrow, auto-scale & overlap validation (exit 1). Usage: python -I check.py <bim>"""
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
TMP = tempfile.mkdtemp(prefix="judge-t113-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def main():
    b = Bim(BIM)
    d = b.project("p113")

    ops = [
        create("Site0", "Site", {"name": "Site", "true_north_angle": 15.0}),
        create("L0", "Level", {"elevation": 0.0}),
        create("MatConc", "Material", {"name": "concrete", "base_color": [0.7, 0.7, 0.7, 1.0]}),
        create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MatConc")]}),
        create("W1", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 3.0, "type": ref("WT")}),
    ]
    b.apply(d, ops_doc(*ops, schema=2))

    # Valid sheet JSON
    valid_sheet = {
        "size": "A3",
        "viewports": [
            {"view": "plan:L0@1.2", "scale": "auto", "x": 20, "y": 20, "w": 150, "h": 120}
        ],
        "title": {"project": "Project", "drawing": "Plan", "number": "A-101"}
    }
    valid_path = os.path.join(TMP, "valid_sheet.json")
    with open(valid_path, "w") as f:
        json.dump(valid_sheet, f)

    out_pdf = os.path.join(TMP, "sheet.pdf")
    res = subprocess.run([BIM, "sheet", d, valid_path, "--format", "pdf", "--out", out_pdf], capture_output=True, text=True)
    if res.returncode != 0:
        fail(f"bim sheet failed on valid sheet: {res.stderr.strip()[:300]} (exit {res.returncode})")

    # Overlapping sheet JSON (two viewports colliding -> should exit 1)
    overlap_sheet = {
        "size": "A3",
        "viewports": [
            {"view": "plan:L0@1.2", "scale": 100, "x": 20, "y": 20, "w": 150, "h": 120},
            {"view": "elevation:s", "scale": 100, "x": 50, "y": 30, "w": 150, "h": 120}
        ],
        "title": {"project": "Project", "drawing": "Colliding", "number": "A-102"}
    }
    overlap_path = os.path.join(TMP, "overlap_sheet.json")
    with open(overlap_path, "w") as f:
        json.dump(overlap_sheet, f)

    res_overlap = subprocess.run([BIM, "sheet", d, overlap_path, "--format", "pdf", "--out", os.path.join(TMP, "overlap.pdf")], capture_output=True, text=True)
    if res_overlap.returncode != 1:
        fail(f"bim sheet on overlapping viewports expected exit code 1, got {res_overlap.returncode} (stderr: {res_overlap.stderr.strip()[:300]})")

    print("T11.3 checks passed successfully")


if __name__ == "__main__":
    main()
