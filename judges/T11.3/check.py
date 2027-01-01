"""T11.3 oracle: smart sheet composition, viewport headers, scale bars, North arrow, auto-scale & overlap validation (exit 1). Usage: python -I check.py <bim>"""
import atexit
import json
import os
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

import ezdxf
from pypdf import PdfReader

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

    b.apply(d, ops_doc(
        create("S0", "Site", {"name": "Site", "true_north_angle": 0.0}),
        create("L0", "Level", {"elevation": 0.0}),
        create("M_CONC", "Material", {"name": "concrete", "base_color": "#b0b0b0", "hatch_pattern": "concrete"}),
        create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M_CONC")]}),
        create("W1", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 8, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("W2", "Wall", {"level": ref("L0"), "x1": 8, "y1": 0, "x2": 8, "y2": 6, "height": 3.0, "type": ref("WT")}),
    ))

    # 1. Valid multi-viewport A3 sheet with auto-scale
    valid_sheet = {
        "size": "A3",
        "viewports": [
            {"view": "plan:L0@1.2", "scale": "auto", "x": 15, "y": 145, "w": 170, "h": 130, "title": "Ground Floor Plan"},
            {"view": "elevation:s", "scale": 100, "x": 200, "y": 145, "w": 170, "h": 130, "title": "South Elevation"},
        ],
        "title": {"project": "Judge Hall", "drawing": "Plans & Elevations", "number": "A-101"},
    }
    valid_path = os.path.join(TMP, "valid_sheet.json")
    with open(valid_path, "w") as f:
        json.dump(valid_sheet, f)

    out_svg0 = os.path.join(TMP, "sheet_n0.svg")
    out_dxf = os.path.join(TMP, "sheet.dxf")
    out_pdf = os.path.join(TMP, "sheet.pdf")
    b.run(["sheet", d, valid_path, "--format", "svg", "--out", out_svg0])
    b.run(["sheet", d, valid_path, "--format", "dxf", "--out", out_dxf])
    b.run(["sheet", d, valid_path, "--format", "pdf", "--out", out_pdf])

    # Check DXF audit + text
    doc = ezdxf.readfile(out_dxf)
    aud = doc.audit()
    if aud.has_errors:
        fail(f"ezdxf audit reported {len(aud.errors)} errors in sheet.dxf")
    dxf_text = "\n".join(
        e.plain_text() if e.dxftype() == "MTEXT" else e.dxf.get("text", "")
        for e in doc.modelspace()
        if e.dxftype() in ("TEXT", "MTEXT")
    )
    if "1:" not in dxf_text:
        fail(f"DXF sheet missing scale label (e.g. '1:...'); got: {dxf_text[:300]!r}")

    # Check PDF text
    pdf_text = "\n".join(p.extract_text() or "" for p in PdfReader(out_pdf).pages)
    for tok in ("Judge Hall", "A-101", "1:"):
        if tok not in pdf_text:
            fail(f"PDF sheet missing {tok!r}; got: {pdf_text[:300]!r}")

    # Check SVG text + scale bar
    svg0_raw = open(out_svg0, encoding="utf-8").read()
    tree0 = ET.fromstring(svg0_raw)
    svg_text = " ".join("".join(el.itertext()) for el in tree0.iter() if el.tag.split("}")[-1] == "text")
    for tok in ("Judge Hall", "A-101", "1:"):
        if tok not in svg_text:
            fail(f"SVG sheet missing {tok!r}; got: {svg_text[:300]!r}")

    # 2. Rotating Site.true_north_angle must change the rendered North arrow in SVG
    b.apply(d, ops_doc({"op": "set", "id": "S0", "key": "true_north_angle", "value": 0.5235987756}), name="north.json")
    out_svg1 = os.path.join(TMP, "sheet_n30.svg")
    b.run(["sheet", d, valid_path, "--format", "svg", "--out", out_svg1])
    svg1_raw = open(out_svg1, encoding="utf-8").read()
    if svg0_raw == svg1_raw:
        fail("changing Site.true_north_angle from 0 to 30° did not alter the SVG sheet (North arrow not rotated)")

    # 3. Overlapping viewports MUST exit 1 with a diagnostic on stderr
    overlap_sheet = {
        "size": "A3",
        "viewports": [
            {"view": "plan:L0@1.2", "scale": 100, "x": 20, "y": 20, "w": 150, "h": 120},
            {"view": "elevation:s", "scale": 100, "x": 50, "y": 30, "w": 150, "h": 120},
        ],
        "title": {"project": "Project", "drawing": "Colliding", "number": "A-102"},
    }
    overlap_path = os.path.join(TMP, "overlap_sheet.json")
    with open(overlap_path, "w") as f:
        json.dump(overlap_sheet, f)

    r_ov = subprocess.run([BIM, "sheet", d, overlap_path, "--format", "pdf", "--out", os.path.join(TMP, "overlap.pdf")],
                          capture_output=True, text=True)
    if r_ov.returncode != 1:
        fail(f"overlapping viewports expected exit 1, got {r_ov.returncode} (stderr: {r_ov.stderr.strip()[:300]})")
    if not r_ov.stderr.strip():
        fail("overlapping viewports exited 1 with empty stderr diagnostic")

    print("T11.3 judge: all checks passed")


if __name__ == "__main__":
    main()
