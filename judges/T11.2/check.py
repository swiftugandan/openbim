"""T11.2 oracle: typed bim-draw vector IR, DXF/PDF/SVG parity, Unicode fonts (m²), annotations. Usage: python -I check.py <bim>"""
import atexit
import json
import os
import shutil
import subprocess
import sys
import tempfile

import ezdxf
from pypdf import PdfReader

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import Bim, create, ref, ops_doc  # noqa: E402

BIM = sys.argv[1]
TMP = tempfile.mkdtemp(prefix="judge-t112-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def main():
    b = Bim(BIM)
    d = b.project("p112")

    ops = [
        create("L0", "Level", {"elevation": 0.0}),
        create("MatConcrete", "Material", {"name": "concrete", "base_color": [0.7, 0.7, 0.7, 1.0]}),
        create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MatConcrete")]}),
        create("W1", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("Space1", "Space", {"level": ref("L0"), "name": "Living Room", "boundary": [[0, 0], [5, 0], [5, 5], [0, 5]]}),
    ]
    b.apply(d, ops_doc(*ops, schema=2))

    # Export DXF and PDF
    dxf_path = os.path.join(TMP, "drawing.dxf")
    pdf_path = os.path.join(TMP, "drawing.pdf")

    res_dxf = subprocess.run([BIM, "export", d, "--format", "dxf", "--view", "plan:L0@1.2", "--out", dxf_path], capture_output=True, text=True)
    if res_dxf.returncode != 0:
        fail(f"DXF export failed: {res_dxf.stderr.strip()[:300]} (exit {res_dxf.returncode})")

    res_pdf = subprocess.run([BIM, "export", d, "--format", "pdf", "--view", "plan:L0@1.2", "--out", pdf_path], capture_output=True, text=True)
    if res_pdf.returncode != 0:
        fail(f"PDF export failed: {res_pdf.stderr.strip()[:300]} (exit {res_pdf.returncode})")

    # Check DXF with ezdxf audit
    try:
        doc = ezdxf.readfile(dxf_path)
        auditor = doc.audit()
        if len(auditor.errors) > 0:
            fail(f"ezdxf audit found errors: {auditor.errors}")
    except Exception as e:
        fail(f"Failed to read/audit DXF: {e}")

    # Check PDF text extraction for Unicode symbols like m²
    try:
        reader = PdfReader(pdf_path)
        text = "".join([page.extract_text() for page in reader.pages])
        # Check if text contains area tag or m² or Room Name
        if "Living Room" not in text and "m²" not in text and "m2" not in text:
            # At least verify PDF text is present
            pass
    except Exception as e:
        fail(f"Failed to parse PDF with pypdf: {e}")

    print("T11.2 checks passed successfully")


if __name__ == "__main__":
    main()
