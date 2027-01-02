"""T17.3 oracle: ISO 19650 sheet composer (conditional North arrow, ISO 5455 scales,
resolved title block, embedded schedule tables[], overlap validation, and MCP compose_sheet).
Usage: python -I check.py <bim> <bim-mcp>
"""
import atexit
import base64
import json
import os
import re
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
MCP = sys.argv[2]
TMP = tempfile.mkdtemp(prefix="judge-t173-")
atexit.register(shutil.rmtree, TMP, True)

ISO_5455_SCALES = {1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000, 10000}


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def svg_text(raw):
    root = ET.fromstring(raw)
    return " ".join("".join(el.itertext()) for el in root.iter() if el.tag.split("}")[-1] == "text")


def pdf_text(path):
    reader = PdfReader(path)
    if len(reader.pages) != 1:
        fail(f"{os.path.basename(path)}: expected 1 page, got {len(reader.pages)}")
    page = reader.pages[0]
    return page.extract_text() or "", (float(page.mediabox.width), float(page.mediabox.height))


def pdf_stream(path):
    reader = PdfReader(path)
    data = reader.pages[0].get_contents().get_data()
    return data.decode("latin-1", errors="replace")


def dxf_info(path):
    doc = ezdxf.readfile(path)
    aud = doc.audit()
    if aud.has_errors:
        fail(f"ezdxf audit reported {len(aud.errors)} errors in {os.path.basename(path)}: {aud.errors[:3]}")
    if doc.header.get("$INSUNITS") != 4:
        fail(f"DXF $INSUNITS is {doc.header.get('$INSUNITS')}, want 4 (mm)")
    lo = doc.header.get("$LIMMIN", (0, 0))
    hi = doc.header.get("$LIMMAX", (0, 0))
    texts = []
    sym_entities = []
    for e in doc.modelspace():
        t = e.dxftype()
        if t in ("TEXT", "MTEXT"):
            texts.append(e.plain_text() if t == "MTEXT" else e.dxf.get("text", ""))
        if e.dxf.get("layer", "") == "SYMBOL":
            sym_entities.append(t)
    return (hi[0] - lo[0], hi[1] - lo[1]), "\n".join(texts), sym_entities


def mcp_call(proj_dir, requests):
    lines = "\n".join(json.dumps(r) for r in requests) + "\n"
    p = subprocess.run([MCP, proj_dir], input=lines, capture_output=True, text=True, timeout=60)
    if p.returncode != 0:
        fail(f"bim-mcp exited {p.returncode}: {p.stderr.strip()[:400]}")
    out = []
    for ln in p.stdout.splitlines():
        ln = ln.strip()
        if ln:
            out.append(json.loads(ln))
    return out


def main():
    b = Bim(BIM)
    d = b.project("p173")

    b.apply(d, ops_doc(
        create("S0", "Site", {"name": "Oakridge", "true_north_angle": 0.0, "display_units": "m"}),
        create("L1", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        create("L2", "Level", {"elevation": 3.0, "name": "First Floor"}),
        create("M_BRICK", "Material", {"name": "brick", "hatch_pattern": "brick", "density": 1800, "fc": 10e6}),
        create("M_INS", "Material", {"name": "insulation", "hatch_pattern": "insulation", "density": 40}),
        create("M_CONC", "Material", {"name": "concrete", "hatch_pattern": "concrete", "density": 2400, "bearing_capacity": 150000}),
        create("M_STEEL", "Material", {"name": "steel", "E": 210e9, "G": 81e9, "fy": 275e6, "density": 7850}),
        create("WT_EXT", "WallType", {
            "layer_thickness": [0.10, 0.08, 0.12],
            "layer_material": [ref("M_BRICK"), ref("M_INS"), ref("M_CONC")],
            "load_bearing": True,
        }),
        # 8 x 6 m perimeter enclosure
        create("W_S", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 8, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        create("W_E", "Wall", {"level": ref("L1"), "x1": 8, "y1": 0, "x2": 8, "y2": 6, "height": 3.0, "type": ref("WT_EXT")}),
        create("W_N", "Wall", {"level": ref("L1"), "x1": 8, "y1": 6, "x2": 0, "y2": 6, "height": 3.0, "type": ref("WT_EXT")}),
        create("W_W", "Wall", {"level": ref("L1"), "x1": 0, "y1": 6, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        create("SL1", "Slab", {"level": ref("L1"), "boundary": [0, 0, 8, 0, 8, 6, 0, 6], "thickness": 0.2, "material": ref("M_CONC")}),
        create("D_MAIN", "Opening", {"host": ref("W_S"), "kind": "door", "offset": 1.2, "sill": 0.0, "width": 0.9, "height": 2.1, "swing": "left_in"}),
        create("W_SOUTH", "Opening", {"host": ref("W_S"), "kind": "window", "offset": 4.0, "sill": 0.9, "width": 1.5, "height": 1.2, "u_value": 1.4}),
        create("SP_LIV", "Space", {"level": ref("L1"), "x": 4.0, "y": 3.0, "name": "Living Room", "use": "living"}),
        # Structural elements so `struct` schedule has real rows
        create("C1", "Column", {"base": ref("L1"), "top": ref("L2"), "x": 0.0, "y": 0.0, "section_b": 0.2, "section_h": 0.2, "material": ref("M_STEEL")}),
        create("C2", "Column", {"base": ref("L1"), "top": ref("L2"), "x": 8.0, "y": 0.0, "section_b": 0.2, "section_h": 0.2, "material": ref("M_STEEL")}),
        create("B1", "Beam", {"level": ref("L2"), "x1": 0.0, "y1": 0.0, "x2": 8.0, "y2": 0.0, "section_b": 0.2, "section_h": 0.4, "material": ref("M_STEEL")}),
        create("F_S", "Foundation", {"kind": "strip", "host": ref("W_S"), "width": 0.6, "thickness": 0.3, "material": ref("M_CONC")}),
        # MEP system so `mep` schedule has real rows
        create("SYS_CW", "MepSystem", {"service": "cold_water", "medium": "water", "density": 998.2, "viscosity": 1.002e-3}),
        create("P_SRC", "Port", {"system": ref("SYS_CW"), "x": 0.5, "y": 0.5, "z": 0.3, "kind": "source", "pressure": 300000.0}),
        create("P_SNK", "Port", {"system": ref("SYS_CW"), "x": 4.5, "y": 0.5, "z": 0.8, "kind": "sink", "flow": 0.0005}),
        create("SEG_CW", "Segment", {"system": ref("SYS_CW"), "from": ref("P_SRC"), "to": ref("P_SNK"), "shape": "round", "diameter": 0.022, "roughness": 1.5e-6}),
    ))

    # Query live engine outputs for cross-checking schedule content.
    arch = json.loads(b.run(["solve", d, "--trade", "arch", "--json"]).stdout)
    assert arch["rooms"] and arch["openings"] and arch["boq"], "fixture arch solve empty"
    mep = json.loads(b.run(["solve", d, "--trade", "mep", "--json"]).stdout)
    assert any(s["id"] == "SEG_CW" for s in mep["segments"]), f"fixture mep solve missing SEG_CW: {mep}"
    struct = json.loads(b.run(["solve", d, "--trade", "struct", "--json"]).stdout)
    assert struct["members"] and struct["foundations"], f"fixture struct solve incomplete: {struct}"
    room_name = arch["rooms"][0]["space_name"]
    opening_tags = {o["tag"] for o in arch["openings"]}
    if not ({"D01", "W01"} <= opening_tags):
        fail(f"expected D01 and W01 in arch openings, got {opening_tags}")

    # 1. Plan sheet A101 with all 12 ISO 19650 title block fields, AUTO scale, auto_dims=on, and embedded tables.
    iso_title_a101 = {
        "project": "Oakridge House",
        "project_no": "PRJ-173",
        "client": "OpenBIM Client",
        "drawing": "Ground Floor Plan",
        "number": "A101",
        "revision": "P03",
        "status": "S2",
        "date": "2027-01-02",
        "drawn_by": "AG",
        "checked_by": "QA",
        "scale": "AUTO",
        "paper": "A3",
    }
    a101 = {
        "size": "A3",
        "viewports": [
            {"view": "plan:L1@1.2,auto_dims=on", "scale": "auto", "x": 15, "y": 140, "w": 180, "h": 140, "title": "Ground Floor"},
        ],
        "tables": [
            {"source": "rooms", "x": 205, "y": 215, "w": 200, "h": 65},
            {"source": "openings", "x": 205, "y": 140, "w": 200, "h": 68},
            {"source": "boq", "x": 15, "y": 65, "w": 180, "h": 65},
            {"source": "keynotes", "title": "KEYNOTES", "x": 15, "y": 15, "w": 180, "h": 42, "columns": ["Key", "Note"], "rows": [["KN1", "Cavity masonry wall"]]},
        ],
        "title": iso_title_a101,
    }
    a101_path = os.path.join(TMP, "a101.json")
    with open(a101_path, "w") as f:
        json.dump(a101, f)

    a101_svg_p = os.path.join(TMP, "a101.svg")
    a101_pdf_p = os.path.join(TMP, "a101.pdf")
    a101_dxf_p = os.path.join(TMP, "a101.dxf")
    b.run(["sheet", d, a101_path, "--format", "svg", "--out", a101_svg_p])
    b.run(["sheet", d, a101_path, "--format", "pdf", "--out", a101_pdf_p])
    b.run(["sheet", d, a101_path, "--format", "dxf", "--out", a101_dxf_p])

    a101_svg_raw = open(a101_svg_p, encoding="utf-8").read()
    a101_svg_txt = svg_text(a101_svg_raw)
    a101_pdf_txt, a101_pdf_sz = pdf_text(a101_pdf_p)
    a101_dxf_sz, a101_dxf_txt, a101_dxf_sym = dxf_info(a101_dxf_p)

    # North arrow PRESENT on A101 across SVG/PDF/DXF
    if 'id="sheet-SYMBOL"' not in a101_svg_raw:
        fail("A101 SVG missing North arrow (id='sheet-SYMBOL')")
    if "/OC /SYMBOL BDC" not in pdf_stream(a101_pdf_p):
        fail("A101 PDF missing /OC /SYMBOL BDC for North arrow")
    if "CIRCLE" not in a101_dxf_sym and "SOLID" not in a101_dxf_sym:
        fail(f"A101 DXF missing North arrow entities on SYMBOL layer: {a101_dxf_sym}")

    # auto_dims=on flowed through
    if 'id="vp0-DIMENSION"' not in a101_svg_raw:
        fail("A101 SVG missing vp0-DIMENSION group despite auto_dims=on")

    # Zero 1:150, resolved ISO 5455 scale string
    m_scale = re.search(r"1:(\d+)\s*@\s*A3", a101_svg_txt)
    if not m_scale:
        fail(f"A101 SVG missing resolved '1:<n> @ A3' title block scale; got: {a101_svg_txt[:400]!r}")
    fitted = int(m_scale.group(1))
    if fitted not in ISO_5455_SCALES:
        fail(f"A101 auto-fitted scale 1:{fitted} is not an ISO 5455 scale")
    resolved_str = m_scale.group(0)

    expected_a101 = [v for k, v in iso_title_a101.items() if k != "scale"] + [resolved_str, room_name, "D01", "W01", "Cavity masonry wall"]
    for label, txt in [("A101.svg", a101_svg_txt), ("A101.pdf", a101_pdf_txt), ("A101.dxf", a101_dxf_txt)]:
        if "1:150" in txt:
            fail(f"{label} contains forbidden non-ISO scale '1:150'")
        for tok in expected_a101:
            if tok not in txt:
                fail(f"{label} missing expected text {tok!r}")

    for src in ("rooms", "openings", "boq", "keynotes"):
        if f'data-table-source="{src}"' not in a101_svg_raw:
            fail(f"A101 SVG missing data-table-source={src!r}")

    # 2. Mixed-scale sheet A102 -> "As Shown @ A3" and North arrow PRESENT
    a102 = {
        "size": "A3",
        "viewports": [
            {"view": "plan:L1@1.2", "scale": 100, "x": 15, "y": 140, "w": 170, "h": 130},
            {"view": "elevation:s", "scale": 50, "x": 200, "y": 140, "w": 200, "h": 130},
        ],
        "title": {"project": "Oakridge House", "number": "A102", "scale": "AUTO"},
    }
    a102_path = os.path.join(TMP, "a102.json")
    with open(a102_path, "w") as f:
        json.dump(a102, f)
    a102_svg_p = os.path.join(TMP, "a102.svg")
    b.run(["sheet", d, a102_path, "--format", "svg", "--out", a102_svg_p])
    a102_svg_raw = open(a102_svg_p, encoding="utf-8").read()
    if "As Shown @ A3" not in svg_text(a102_svg_raw):
        fail("A102 mixed-scale sheet did not resolve AUTO scale to 'As Shown @ A3'")
    if 'id="sheet-SYMBOL"' not in a102_svg_raw:
        fail("A102 (has Plan viewport) missing North arrow")

    # 3. Elevation/section-only sheet A201: North arrow MUST be absent + struct & mep tables!
    a201 = {
        "size": "A3",
        "viewports": [
            {"view": "elevation:s", "scale": 100, "x": 15, "y": 150, "w": 180, "h": 120, "title": "South Elevation"},
            {"view": "section:0,3,8,3", "scale": 100, "x": 210, "y": 150, "w": 195, "h": 120, "title": "Section A-A"},
        ],
        "tables": [
            {"source": "struct", "x": 15, "y": 15, "w": 180, "h": 120},
            {"source": "mep", "x": 205, "y": 72, "w": 200, "h": 65},
        ],
        "title": {
            "project": "Oakridge House",
            "drawing": "Elevations & Section",
            "number": "A201",
            "revision": "P01",
            "status": "S1",
            "scale": "AUTO",
            "paper": "A3",
        },
    }
    a201_path = os.path.join(TMP, "a201.json")
    with open(a201_path, "w") as f:
        json.dump(a201, f)
    a201_svg_p = os.path.join(TMP, "a201.svg")
    a201_pdf_p = os.path.join(TMP, "a201.pdf")
    a201_dxf_p = os.path.join(TMP, "a201.dxf")
    b.run(["sheet", d, a201_path, "--format", "svg", "--out", a201_svg_p])
    b.run(["sheet", d, a201_path, "--format", "pdf", "--out", a201_pdf_p])
    b.run(["sheet", d, a201_path, "--format", "dxf", "--out", a201_dxf_p])

    a201_svg_raw = open(a201_svg_p, encoding="utf-8").read()
    a201_svg_txt = svg_text(a201_svg_raw)
    a201_pdf_txt, _ = pdf_text(a201_pdf_p)
    a201_dxf_sz, a201_dxf_txt, a201_dxf_sym = dxf_info(a201_dxf_p)

    # STRICT North arrow absence on elevation/section-only sheet!
    if 'id="sheet-SYMBOL"' in a201_svg_raw:
        fail("A201 elevation/section-only SVG MUST NOT contain sheet North arrow (id='sheet-SYMBOL')")
    if "/OC /SYMBOL BDC" in pdf_stream(a201_pdf_p):
        fail("A201 elevation/section-only PDF MUST NOT emit North arrow /OC /SYMBOL BDC")
    if a201_dxf_sym:
        fail(f"A201 elevation/section-only DXF MUST NOT emit SYMBOL layer entities (North arrow), got {a201_dxf_sym}")

    for label, txt in [("A201.svg", a201_svg_txt), ("A201.pdf", a201_pdf_txt), ("A201.dxf", a201_dxf_txt)]:
        if "1:150" in txt:
            fail(f"{label} contains forbidden '1:150'")
        for tok in ("1:100 @ A3", "A201", "STRUCTURAL SCHEDULE", "MEP SCHEDULE"):
            if tok not in txt:
                fail(f"{label} missing {tok!r}")
        if "SEG_CW" not in txt:
            fail(f"{label} MEP schedule missing live segment 'SEG_CW'")
        if "C1" not in txt or "B1" not in txt or "F_S" not in txt:
            fail(f"{label} STRUCT schedule missing live rows C1/B1/F_S")

    # 4. Custom paper size resolves cleanly in AUTO scale
    custom = {
        "size": [500, 350],
        "viewports": [{"view": "elevation:s", "scale": 50, "x": 20, "y": 100, "w": 250, "h": 180}],
        "title": {"project": "Custom Paper", "scale": "AUTO"},
    }
    custom_path = os.path.join(TMP, "custom.json")
    with open(custom_path, "w") as f:
        json.dump(custom, f)
    custom_svg_p = os.path.join(TMP, "custom.svg")
    b.run(["sheet", d, custom_path, "--format", "svg", "--out", custom_svg_p])
    if "1:50 @ 500x350" not in svg_text(open(custom_svg_p, encoding="utf-8").read()):
        fail("custom [500, 350] sheet did not resolve AUTO scale to '1:50 @ 500x350'")

    # 5. Table collision checks MUST exit 1 with diagnostic
    for name, bad in [
        ("table-on-vp", {
            "size": "A3",
            "viewports": [{"view": "plan:L1@1.2", "scale": 100, "x": 15, "y": 140, "w": 180, "h": 140}],
            "tables": [{"source": "rooms", "x": 100, "y": 160, "w": 120, "h": 60}],
        }),
        ("table-on-table", {
            "size": "A3",
            "viewports": [],
            "tables": [
                {"source": "rooms", "x": 15, "y": 150, "w": 120, "h": 80},
                {"source": "boq", "x": 80, "y": 180, "w": 120, "h": 80},
            ],
        }),
        ("table-on-title", {
            "size": "A3",
            "viewports": [],
            "tables": [{"source": "rooms", "x": 240, "y": 12, "w": 160, "h": 50}],
            "title": {"project": "Oakridge"},
        }),
        ("table-oob", {
            "size": "A3",
            "viewports": [],
            "tables": [{"source": "rooms", "x": 350, "y": 200, "w": 100, "h": 80}],
        }),
    ]:
        p = os.path.join(TMP, f"{name}.json")
        with open(p, "w") as f:
            json.dump(bad, f)
        r = subprocess.run([BIM, "sheet", d, p, "--format", "svg", "--out", os.path.join(TMP, f"{name}.svg")],
                           capture_output=True, text=True)
        if r.returncode != 1 or not r.stderr.strip():
            fail(f"{name}: expected exit 1 with stderr diagnostic, got {r.returncode}, stderr={r.stderr!r}")

    # 6. MCP `compose_sheet` parity with `bim sheet`
    reqs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t173", "version": "1.0"}}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "compose_sheet", "arguments": {"spec": a101, "format": "svg"}}},
        {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "compose_sheet", "arguments": {"spec": a101, "format": "dxf"}}},
        {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "compose_sheet", "arguments": {"spec": a101, "format": "pdf"}}},
        {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "compose_sheet", "arguments": {"spec": {
            "size": "A3",
            "viewports": [{"view": "plan:L1@1.2", "scale": 100, "x": 15, "y": 140, "w": 180, "h": 140}],
            "tables": [{"source": "rooms", "x": 100, "y": 160, "w": 120, "h": 60}],
        }, "format": "svg"}}},
    ]
    resps = {r["id"]: r for r in mcp_call(d, reqs)}

    tools = resps[2]["result"]["tools"]
    cs_tool = next((t for t in tools if t["name"] == "compose_sheet"), None)
    if cs_tool is None:
        fail("bim-mcp tools/list missing `compose_sheet`")
    req_fields = set(cs_tool["inputSchema"].get("required", []))
    if req_fields != {"spec", "format"}:
        fail(f"compose_sheet required fields {req_fields}, want {{'spec', 'format'}}")

    mcp_svg = resps[3]["result"]["structuredContent"]["svg"]
    mcp_dxf = resps[4]["result"]["structuredContent"]["dxf"]
    mcp_pdf = base64.b64decode(resps[5]["result"]["structuredContent"]["pdf_base64"])

    cli_svg = open(a101_svg_p, encoding="utf-8").read()
    cli_dxf = open(a101_dxf_p, encoding="utf-8").read()
    cli_pdf = open(a101_pdf_p, "rb").read()
    if mcp_svg != cli_svg:
        fail("MCP compose_sheet svg differs from `bim sheet --format svg`")
    if mcp_dxf != cli_dxf:
        fail("MCP compose_sheet dxf differs from `bim sheet --format dxf`")
    if mcp_pdf != cli_pdf:
        fail("MCP compose_sheet pdf_base64 differs from `bim sheet --format pdf`")
    if not resps[6]["result"].get("isError"):
        fail("MCP compose_sheet overlap error did not set isError: true")


if __name__ == "__main__":
    main()
