"""T11.2 oracle: typed bim-draw vector IR, symbology, annotations, DXF/PDF/SVG parity & Unicode m². Usage: python -I check.py <bim>"""
import atexit
import os
import shutil
import sys
import tempfile
import xml.etree.ElementTree as ET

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
        create("S0", "Site", {"name": "Plot", "display_units": "mm"}),
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("M_CONC", "Material", {"name": "concrete", "base_color": "#b0b0b0", "hatch_pattern": "concrete"}),
        create("M_FRM", "Material", {"name": "frame", "base_color": "#222222"}),
        create("M_LEAF", "Material", {"name": "leaf", "base_color": "#8b5a2b"}),
        create("M_GLS", "Material", {"name": "glass", "base_color": "#a8d8ff", "transmission": 0.85}),
        create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M_CONC")]}),
        create("W_S", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 6, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("W_E", "Wall", {"level": ref("L0"), "x1": 6, "y1": 0, "x2": 6, "y2": 5, "height": 3.0, "type": ref("WT")}),
        create("W_N", "Wall", {"level": ref("L0"), "x1": 6, "y1": 5, "x2": 0, "y2": 5, "height": 3.0, "type": ref("WT")}),
        create("W_W", "Wall", {"level": ref("L0"), "x1": 0, "y1": 5, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("D1", "Opening", {
            "host": ref("W_S"), "kind": "door", "offset": 1.0, "sill": 0.0, "width": 0.9, "height": 2.1,
            "swing": "left_in", "open_angle": 0.0, "frame_width": 0.06, "frame_depth": 0.1,
            "frame_material": ref("M_FRM"), "leaf_material": ref("M_LEAF"),
        }),
        create("WIN1", "Opening", {
            "host": ref("W_S"), "kind": "window", "offset": 3.0, "sill": 0.9, "width": 1.8, "height": 1.2,
            "mullions_x": 2, "mullions_y": 0, "frame_width": 0.06, "frame_depth": 0.1,
            "frame_material": ref("M_FRM"), "glass_material": ref("M_GLS"),
        }),
        create("ST", "Stair", {"base": ref("L0"), "top": ref("L1"), "material": ref("M_CONC")}),
        create("SF1", "StairFlight", {"stair": ref("ST"), "x": 4.5, "y": 1.0, "z": 0.0, "angle": 1.57079632679, "width": 1.0, "riser_count": 8, "tread": 0.28}),
        create("SP1", "Space", {"level": ref("L0"), "x": 2.0, "y": 2.5, "name": "Living Room", "use": "living"}),
        create("G_A", "Grid", {"label": "A", "x1": 0.0, "y1": -1.5, "x2": 0.0, "y2": 6.5}),
        create("G_1", "Grid", {"label": "1", "x1": -1.5, "y1": 0.0, "x2": 7.5, "y2": 0.0}),
        create("P1", "Point", {"x": 0.0, "y": 0.0}),
        create("P2", "Point", {"x": 6.0, "y": 0.0}),
        create("DIM1", "Dimension", {"a": ref("P1"), "b": ref("P2"), "view": "plan:L0@1.2", "offset": -0.8}),
    ]
    b.apply(d, ops_doc(*ops, schema=3))

    svg_path = os.path.join(TMP, "plan.svg")
    dxf_path = os.path.join(TMP, "plan.dxf")
    pdf_path = os.path.join(TMP, "plan.pdf")
    elev_svg = os.path.join(TMP, "elev.svg")

    b.run(["export", d, "--format", "svg", "--view", "plan:L0@1.2", "--out", svg_path])
    b.run(["export", d, "--format", "dxf", "--view", "plan:L0@1.2", "--out", dxf_path])
    b.run(["export", d, "--format", "pdf", "--view", "plan:L0@1.2", "--out", pdf_path])
    b.run(["export", d, "--format", "svg", "--view", "elevation:s", "--out", elev_svg])

    # 1. DXF: ezdxf audit 0 errors + arcs/layers/text
    doc = ezdxf.readfile(dxf_path)
    aud = doc.audit()
    if aud.has_errors:
        fail(f"ezdxf audit reported {len(aud.errors)} errors in plan.dxf")
    dxf_types = {e.dxftype() for e in doc.modelspace()}
    dxf_layers = {e.dxf.get("layer", "") for e in doc.modelspace()}
    if "ARC" not in dxf_types:
        fail(f"DXF plan missing ARC entity for door swing (got types: {sorted(dxf_types)})")
    if "GRID" not in dxf_layers:
        fail(f"DXF plan missing GRID layer (got layers: {sorted(dxf_layers)})")

    dxf_text = "\n".join(
        e.plain_text() if e.dxftype() == "MTEXT" else e.dxf.get("text", "")
        for e in doc.modelspace()
        if e.dxftype() in ("TEXT", "MTEXT")
    )
    for token in ("Living Room", "A", "1"):
        if token not in dxf_text:
            fail(f"DXF text missing {token!r}; got: {dxf_text[:300]!r}")

    # 2. PDF: pypdf Unicode text extraction MUST contain "Living Room" and Unicode "m²"
    reader = PdfReader(pdf_path)
    pdf_text = "\n".join(page.extract_text() or "" for page in reader.pages)
    if "Living Room" not in pdf_text:
        fail(f"PDF text missing 'Living Room'; got: {pdf_text[:300]!r}")
    if "m\u00b2" not in pdf_text:
        fail(f"PDF text missing Unicode 'm²' (U+00B2); got: {pdf_text[:300]!r}")

    # 3. SVG: layers, door swing arc, text parity, stair UP arrow
    tree = ET.parse(svg_path)
    root = tree.getroot()
    svg_text = " ".join("".join(el.itertext()) for el in root.iter() if el.tag.split("}")[-1] == "text")
    for token in ("Living Room", "m\u00b2", "A", "1", "UP"):
        if token not in svg_text:
            fail(f"SVG text missing {token!r}; got: {svg_text[:300]!r}")
    svg_layers = {el.get("id") for el in root.iter() if el.tag.split("}")[-1] == "g" and el.get("id")}
    for req in ("CUT", "GRID", "SYMBOL", "ANNOTATION", "DIMENSION"):
        if req not in svg_layers:
            fail(f"SVG missing required layer <g id='{req}'> (have {sorted(svg_layers)})")

    # 4. Elevation Level datum markers (+0.00, +3.00)
    et_elev = ET.parse(elev_svg)
    elev_text = " ".join("".join(el.itertext()) for el in et_elev.getroot().iter() if el.tag.split("}")[-1] == "text")
    if "0.00" not in elev_text or "3.00" not in elev_text:
        fail(f"elevation SVG missing level datum labels (0.00 / 3.00); got: {elev_text[:300]!r}")

    print("T11.2 judge: all checks passed")


if __name__ == "__main__":
    main()
