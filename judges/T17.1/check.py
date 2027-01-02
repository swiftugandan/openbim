"""T17.1 oracle: Elevation/section Opening HLR occlusion, glazing ticks, Site earth-cut hatch,
facade/roof material hatching, Level.name datums, upper-floor stairwell DN + void cross, and
SectionMarker cut lines/arrows/callout bubbles across SVG, DXF (ezdxf), and PDF (pypdf).

Usage: python -I -B judges/T17.1/check.py <bim>
"""
import atexit
import math
import os
import re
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
TMP = tempfile.mkdtemp(prefix="judge-t171-")
atexit.register(shutil.rmtree, TMP, True)

LAYERS = ("CUT", "PROJECTION", "HIDDEN", "HATCH", "DIMENSION", "ANNOTATION", "GRID", "SYMBOL")
SCALE = 10.0  # paper mm per model metre at 1:100


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def parse_path_segments(d):
    """Extract straight line segments ((x0, y0), (x1, y1)) from an SVG path d attribute."""
    toks = re.findall(r"[MmLlZzAaCc]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?", d or "")
    segs = []
    cur = (0.0, 0.0)
    start = (0.0, 0.0)
    cmd = None
    i = 0
    while i < len(toks):
        t = toks[i]
        if re.fullmatch(r"[A-Za-z]", t):
            cmd = t
            i += 1
            if cmd in ("Z", "z"):
                if math.dist(cur, start) > 1e-9:
                    segs.append((cur, start))
                cur = start
            continue
        if cmd in ("M", "m"):
            x, y = float(toks[i]), float(toks[i + 1])
            i += 2
            cur = (x, y) if cmd == "M" else (cur[0] + x, cur[1] + y)
            start = cur
            cmd = "L" if cmd == "M" else "l"
        elif cmd in ("L", "l"):
            x, y = float(toks[i]), float(toks[i + 1])
            i += 2
            nxt = (x, y) if cmd == "L" else (cur[0] + x, cur[1] + y)
            if math.dist(cur, nxt) > 1e-9:
                segs.append((cur, nxt))
            cur = nxt
        elif cmd in ("A", "a"):
            # Skip arc args (rx, ry, rot, large, sweep, x, y)
            x, y = float(toks[i + 5]), float(toks[i + 6])
            i += 7
            cur = (x, y) if cmd == "A" else (cur[0] + x, cur[1] + y)
        elif cmd in ("C", "c"):
            x, y = float(toks[i + 4]), float(toks[i + 5])
            i += 6
            cur = (x, y) if cmd == "C" else (cur[0] + x, cur[1] + y)
        else:
            i += 1
    return segs


def parse_svg(path):
    tree = ET.parse(path)
    root = tree.getroot()
    vb = [float(x) for x in root.get("viewBox", "0 0 100 100").split()]
    layers = {l: {"segs": {}, "texts": [], "circles": [], "filled_polys": {}} for l in LAYERS}
    all_texts = []
    for g in root:
        if g.tag.split("}")[-1] != "g":
            continue
        lid = g.get("id")
        if lid not in layers:
            continue
        ld = layers[lid]
        for el in g.iter():
            tag = el.tag.split("}")[-1]
            ent = el.get("data-entity", "")
            if tag == "path":
                segs = parse_path_segments(el.get("d", ""))
                if segs:
                    ld["segs"].setdefault(ent, []).extend(segs)
                fill = el.get("fill")
                if fill and fill != "none":
                    ld["filled_polys"].setdefault(ent, []).append((fill, segs))
            elif tag == "circle":
                ld["circles"].append((ent, float(el.get("cx", "0")), float(el.get("cy", "0")), float(el.get("r", "0")), el.get("fill")))
            elif tag == "text":
                txt = "".join(el.itertext()).strip()
                ld["texts"].append((ent, txt, float(el.get("x", "0")), float(el.get("y", "0"))))
                all_texts.append(txt)
    return vb, layers, all_texts


def dxf_texts(doc):
    out = []
    for e in doc.modelspace():
        if e.dxftype() == "MTEXT":
            out.append(e.plain_text().strip())
        elif e.dxftype() == "TEXT":
            out.append(e.dxf.get("text", "").strip())
    return out


def dxf_xdata_id(entity):
    try:
        tags = entity.get_xdata("OPENBIM")
        for code, val in tags:
            if code == 1000:
                return val
    except Exception:
        return ""
    return ""


def pdf_text(path):
    reader = PdfReader(path)
    return "\n".join(page.extract_text() or "" for page in reader.pages)


def build_project(b):
    d = b.project("p171")
    # Sloped terrain surrounding a 10m x 7m two-storey building.
    tverts = [
        -4, -4, -0.2,
        14, -4, 0.2,
        14, 12, 0.3,
        -4, 12, -0.1,
    ]
    ttris = [0, 1, 2, 0, 2, 3]
    ops = [
        create("SITE", "Site", {
            "name": "Plot",
            "ground_elevation": 0.0,
            "earth_depth": 1.5,
            "display_units": "mm",
            "terrain_vertices": tverts,
            "terrain_triangles": ttris,
        }),
        create("L0", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        create("L1", "Level", {"elevation": 3.0, "name": "First Floor"}),
        create("L2", "Level", {"elevation": 6.0}),  # No name -> fallback to L2
        create("M_BRICK", "Material", {"name": "Facing Brick", "texture": "brick", "hatch_pattern": "brick", "base_color": "#b05540"}),
        create("M_INSUL", "Material", {"name": "Mineral Wool", "hatch_pattern": "insulation", "base_color": "#ebd880"}),
        create("M_PLASTER", "Material", {"name": "Interior Plaster", "texture": "plaster", "hatch_pattern": "ansi31", "base_color": "#eeeeee"}),
        create("M_SLATE", "Material", {"name": "Roof Slate", "texture": "slate", "base_color": "#4a525c"}),
        create("M_CONC", "Material", {"name": "Concrete", "hatch_pattern": "concrete", "base_color": "#9a9a9a"}),
        create("M_FRAME", "Material", {"name": "Oak Frame", "base_color": "#3b2c20"}),
        create("M_LEAF", "Material", {"name": "Timber Leaf", "base_color": "#6b4423"}),
        create("M_GLASS", "Material", {"name": "Clear Glazing", "transmission": 0.80, "base_color": "#a8d8ff"}),
        # Layer 0 is on LEFT looking x1->x2; walls run clockwise so LEFT = exterior!
        create("WT_EXT", "WallType", {
            "layer_thickness": [0.10, 0.10, 0.10],
            "layer_material": [ref("M_BRICK"), ref("M_INSUL"), ref("M_PLASTER")],
        }),
        create("WT_INT", "WallType", {"layer_thickness": [0.12], "layer_material": [ref("M_PLASTER")]}),
        # Ground floor shell (clockwise: left = outward exterior brick face).
        create("W0_S", "Wall", {"level": ref("L0"), "x1": 10, "y1": 0, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        create("W0_W", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 0, "y2": 7, "height": 3.0, "type": ref("WT_EXT")}),
        create("W0_N", "Wall", {"level": ref("L0"), "x1": 0, "y1": 7, "x2": 10, "y2": 7, "height": 3.0, "type": ref("WT_EXT")}),
        create("W0_E", "Wall", {"level": ref("L0"), "x1": 10, "y1": 7, "x2": 10, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        # First floor shell.
        create("W1_S", "Wall", {"level": ref("L1"), "x1": 10, "y1": 0, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        create("W1_W", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 0, "y2": 7, "height": 3.0, "type": ref("WT_EXT")}),
        create("W1_N", "Wall", {"level": ref("L1"), "x1": 0, "y1": 7, "x2": 10, "y2": 7, "height": 3.0, "type": ref("WT_EXT")}),
        create("W1_E", "Wall", {"level": ref("L1"), "x1": 10, "y1": 7, "x2": 10, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        # Slabs and stairwell void on L1.
        create("SL0", "Slab", {"level": ref("L0"), "boundary": [0, 0, 10, 0, 10, 7, 0, 7], "thickness": 0.25, "material": ref("M_CONC")}),
        create("SL1", "Slab", {"level": ref("L1"), "boundary": [0, 0, 10, 0, 10, 7, 0, 7], "thickness": 0.25, "material": ref("M_CONC")}),
        create("SO_STAIR", "SlabOpening", {"host": ref("SL1"), "boundary": [6.0, 2.0, 7.2, 2.0, 7.2, 5.2, 6.0, 5.2]}),
        # Strip foundation under W0_S (below grade in sections).
        create("FND_S", "Foundation", {"kind": "strip", "host": ref("W0_S"), "width": 0.6, "depth": 0.1, "thickness": 0.4, "material": ref("M_CONC")}),
        # Exterior windows & doors on W0_S (remember W0_S runs (10,0)->(0,0), so offset is measured from x=10!).
        # offset 6.5..8.5 -> x = 1.5..3.5
        create("WIN_GF", "Opening", {
            "host": ref("W0_S"), "kind": "window", "offset": 6.5, "sill": 0.9, "width": 2.0, "height": 1.4,
            "casement_sash": True, "mullions_x": 2, "mullions_y": 1,
            "sill_projection": 0.08, "lintel": True, "lintel_height": 0.215,
            "frame_material": ref("M_FRAME"), "glass_material": ref("M_GLASS"),
        }),
        # offset 4.4..5.5 -> x = 4.5..5.6
        create("DOOR_GF", "Opening", {
            "host": ref("W0_S"), "kind": "door", "offset": 4.4, "sill": 0.0, "width": 1.1, "height": 2.1,
            "panel_style": "solid", "swing": "left_in", "open_angle": 0.0,
            "frame_material": ref("M_FRAME"), "leaf_material": ref("M_LEAF"),
        }),
        # offset 1.2..3.0 -> x = 7.0..8.8 (closed double French glazed door)
        create("FRENCH_GF", "Opening", {
            "host": ref("W0_S"), "kind": "door", "offset": 1.2, "sill": 0.0, "width": 1.8, "height": 2.1,
            "panel_style": "french", "swing": "double", "open_angle": 0.0,
            "frame_material": ref("M_FRAME"), "leaf_material": ref("M_LEAF"), "glass_material": ref("M_GLASS"),
        }),
        # Upper-floor window on W1_S: offset 6.5..8.5 -> x = 1.5..3.5
        create("WIN_FF", "Opening", {
            "host": ref("W1_S"), "kind": "window", "offset": 6.5, "sill": 0.9, "width": 2.0, "height": 1.3,
            "casement_sash": True, "mullions_x": 1, "sill_projection": 0.08,
            "frame_material": ref("M_FRAME"), "glass_material": ref("M_GLASS"),
        }),
        # Interior elements directly behind closed exterior windows and doors.
        create("W0_INT", "Wall", {"level": ref("L0"), "x1": 1.0, "y1": 3.0, "x2": 9.0, "y2": 3.0, "height": 2.8, "type": ref("WT_INT")}),
        create("W1_INT", "Wall", {"level": ref("L1"), "x1": 1.0, "y1": 3.0, "x2": 9.0, "y2": 3.0, "height": 2.8, "type": ref("WT_INT")}),
        create("COL_INT", "Column", {"x": 5.0, "y": 2.5, "base": ref("L0"), "top": ref("L1"), "section_b": 0.3, "section_h": 0.3, "material": ref("M_CONC")}),
        create("PROD_SOFA", "Product", {
            "catalog": "cat", "catalog_version": "1", "sku": "SOFA1", "category": "furniture",
            "name": "Sofa", "manufacturer": "Test", "geometry_template": "sofa", "size": [1.8, 0.9, 0.85],
        }),
        create("FURN_SOFA", "Furniture", {"level": ref("L0"), "x": 2.5, "y": 2.0, "angle": 0.0, "product": ref("PROD_SOFA")}),
        # Stair directly behind FRENCH_GF and ascending into SO_STAIR on L1.
        create("STAIR", "Stair", {"base": ref("L0"), "top": ref("L1"), "material": ref("M_CONC")}),
        create("SF1", "StairFlight", {
            "stair": ref("STAIR"), "x": 6.6, "y": 1.6, "z": 0.0,
            "angle": math.pi / 2.0, "width": 1.0, "riser_count": 15, "tread": 0.24,
        }),
        # Pitched slate roof over L2.
        create("ROOF", "Roof", {"level": ref("L2"), "material": ref("M_SLATE")}),
        create("RP_S", "RoofPlane", {
            "roof": ref("ROOF"), "boundary": [-0.3, -0.3, 10.3, -0.3, 10.3, 3.5, -0.3, 3.5],
            "slope": 0.5, "angle": math.pi / 2.0, "thickness": 0.20, "base": 0.0,
        }),
        create("RP_N", "RoofPlane", {
            "roof": ref("ROOF"), "boundary": [-0.3, 3.5, 10.3, 3.5, 10.3, 7.3, -0.3, 7.3],
            "slope": 0.5, "angle": -math.pi / 2.0, "thickness": 0.20, "base": 1.9,
        }),
        # SectionMarkers on plan.
        create("SM_A", "SectionMarker", {"label": "A", "x1": 5.0, "y1": -1.5, "x2": 5.0, "y2": 8.5, "direction": "right", "sheet_ref": "A201"}),
        create("SM_B", "SectionMarker", {"label": "B", "x1": -1.5, "y1": 3.5, "x2": 11.5, "y2": 3.5, "direction": "left"}),
    ]
    b.apply(d, ops_doc(*ops, schema=3))
    return d


def export_all(b, d, view, stem):
    paths = {}
    for fmt in ("svg", "dxf", "pdf"):
        out = os.path.join(TMP, f"{stem}.{fmt}")
        b.run(["export", d, "--format", fmt, "--view", view, "--out", out])
        if not os.path.exists(out) or os.path.getsize(out) == 0:
            fail(f"empty {fmt} output for {view}")
        paths[fmt] = out
    return paths


def check_dxf_audit(path):
    doc = ezdxf.readfile(path)
    aud = doc.audit()
    if aud.has_errors:
        fail(f"ezdxf audit reported {len(aud.errors)} errors in {os.path.basename(path)}: {aud.errors[:3]}")
    return doc


def main():
    b = Bim(BIM)
    d = build_project(b)
    interior_ids = {"W0_INT", "W1_INT", "COL_INT", "FURN_SOFA", "STAIR", "SF1"}

    # 1. South elevation (default hidden=off) + contrast hidden=on
    elev = export_all(b, d, "elevation:s", "elev_s")
    elev_on_svg = os.path.join(TMP, "elev_s_on.svg")
    b.run(["export", d, "--format", "svg", "--view", "elevation:s;hidden=on", "--out", elev_on_svg])
    _, el_l, el_txt = parse_svg(elev["svg"])
    _, el_on_l, _ = parse_svg(elev_on_svg)

    # Zero interior leak on hidden=off
    if el_l["HIDDEN"]["segs"]:
        fail(f"elevation:s (hidden=off) emitted HIDDEN segments: {list(el_l['HIDDEN']['segs'])}")
    proj_ents = set(el_l["PROJECTION"]["segs"])
    leaked = proj_ents & interior_ids
    if leaked:
        fail(f"elevation:s (hidden=off) leaked interior entities through closed exterior openings: {sorted(leaked)}")
    # Contrast: hidden=on MUST show interior elements behind closed facade
    on_hidden_ents = set(el_on_l["HIDDEN"]["segs"])
    if not (on_hidden_ents & interior_ids):
        fail(f"elevation:s;hidden=on sanity check failed: no interior entities in HIDDEN ({sorted(on_hidden_ents)})")

    # Crisp Opening frame/sill/mullion/panel details present on PROJECTION
    for oid, min_segs in [("WIN_GF", 12), ("DOOR_GF", 6), ("FRENCH_GF", 12), ("WIN_FF", 8)]:
        cnt = len(el_l["PROJECTION"]["segs"].get(oid, []))
        if cnt < min_segs:
            fail(f"elevation:s opening {oid} has only {cnt} PROJECTION segments (want >= {min_segs})")

    # Glazing reflection ticks (45 deg diagonal strokes) on glazed openings only, NOT solid door
    hatch_segs = el_l["HATCH"]["segs"]
    for gid in ("WIN_GF", "FRENCH_GF", "WIN_FF"):
        g_segs = hatch_segs.get(gid, [])
        diag = [s for s in g_segs if abs(abs(s[1][0] - s[0][0]) - abs(s[1][1] - s[0][1])) < 0.05 and math.dist(s[0], s[1]) > 0.2]
        if not diag:
            fail(f"elevation:s glazed opening {gid} missing diagonal glazing reflection ticks on HATCH (got {len(g_segs)} segs)")
    if hatch_segs.get("DOOR_GF"):
        fail(f"solid door DOOR_GF unexpectedly emitted glazing ticks on HATCH: {hatch_segs['DOOR_GF']}")

    # Site earth-cut only: ZERO PROJECTION/HIDDEN lines for SITE; CUT grade + diagonal HATCH lines
    if "SITE" in el_l["PROJECTION"]["segs"] or "SITE" in el_l["HIDDEN"]["segs"]:
        fail("SITE leaked projected/hidden solid box lines on elevation:s")
    if "SITE" not in el_l["CUT"]["segs"]:
        fail("SITE missing ground grade line on CUT layer in elevation:s")
    site_h = hatch_segs.get("SITE", [])
    pos_diag = sum(1 for (a, b) in site_h if (b[0] - a[0]) * (b[1] - a[1]) < 0)  # SVG y-down -> model +45 deg
    neg_diag = sum(1 for (a, b) in site_h if (b[0] - a[0]) * (b[1] - a[1]) > 0)  # SVG y-down -> model -45 deg
    if pos_diag < 4 or neg_diag < 4:
        fail(f"SITE earth-cut hatch missing alternating ISO diagonals on elevation:s (pos={pos_diag}, neg={neg_diag})")

    # Facade brick hatching on W0_S/W1_S (horizontal courses, zero bleed inside WIN_GF/DOOR_GF/FRENCH_GF/WIN_FF!)
    w0_h = hatch_segs.get("W0_S", [])
    w1_h = hatch_segs.get("W1_S", [])
    horiz_w0 = [s for s in w0_h if abs(s[1][1] - s[0][1]) < 1e-3 and abs(s[1][0] - s[0][0]) > 0.5]
    horiz_w1 = [s for s in w1_h if abs(s[1][1] - s[0][1]) < 1e-3 and abs(s[1][0] - s[0][0]) > 0.5]
    if len(horiz_w0) < 5 or len(horiz_w1) < 5:
        fail(f"expected horizontal brick coursing on W0_S/W1_S in elevation:s (got {len(horiz_w0)}, {len(horiz_w1)})")

    # Verify zero brick hatch line midpoints land strictly inside any Opening projected bbox
    for oid in ("WIN_GF", "DOOR_GF", "FRENCH_GF", "WIN_FF"):
        pts = [p for seg in el_l["PROJECTION"]["segs"][oid] for p in seg]
        # Inset strictly inside outer frame & excluding sill/lintel margin
        ox0 = min(p[0] for p in pts) + 1.0
        ox1 = max(p[0] for p in pts) - 1.0
        oy0 = min(p[1] for p in pts) + 2.5
        oy1 = max(p[1] for p in pts) - 1.0
        for wid, segs in (("W0_S", w0_h), ("W1_S", w1_h)):
            for a, b_pt in segs:
                mx, my = 0.5 * (a[0] + b_pt[0]), 0.5 * (a[1] + b_pt[1])
                if ox0 < mx < ox1 and oy0 < my < oy1:
                    fail(f"brick hatch of {wid} leaked inside opening {oid} at paper ({mx:.2f}, {my:.2f})")

    # Roof slate hatching on RP_S
    rp_h = hatch_segs.get("RP_S", [])
    horiz_rp = [s for s in rp_h if abs(s[1][1] - s[0][1]) < 1e-3 and abs(s[1][0] - s[0][0]) > 0.5]
    if len(horiz_rp) < 4:
        fail(f"expected slate roof hatching on RP_S in elevation:s (got {len(horiz_rp)} horizontal lines)")

    # Level.name datums across SVG, DXF, PDF (+ fallback L2)
    elev_doc = check_dxf_audit(elev["dxf"])
    elev_dxf_txt = "\n".join(dxf_texts(elev_doc))
    elev_pdf_txt = pdf_text(elev["pdf"])
    for want in ("Ground Floor +0.000", "First Floor +3.000", "L2 +6.000"):
        if want not in " ".join(el_txt):
            fail(f"elevation SVG missing datum {want!r}; got texts: {el_txt}")
        if want not in elev_dxf_txt:
            fail(f"elevation DXF missing datum {want!r}; got texts: {elev_dxf_txt!r}")
        if want not in elev_pdf_txt:
            fail(f"elevation PDF missing datum {want!r}; got texts: {elev_pdf_txt!r}")

    # DXF EARTH HATCH + W0_S/RP_S material hatch lines + zero SITE projected lines
    dxf_earth_hatches = [
        e for e in elev_doc.modelspace()
        if e.dxftype() == "HATCH" and dxf_xdata_id(e) == "SITE" and e.dxf.get("pattern_name", "").upper() == "EARTH"
    ]
    if not dxf_earth_hatches:
        fail("elevation DXF missing EARTH HATCH entity for SITE")
    dxf_site_proj = [
        e for e in elev_doc.modelspace()
        if dxf_xdata_id(e) == "SITE" and e.dxf.get("layer") in ("PROJECTION", "HIDDEN")
    ]
    if dxf_site_proj:
        fail(f"elevation DXF emitted {len(dxf_site_proj)} PROJECTION/HIDDEN entities for SITE")
    dxf_hatch_ents = {dxf_xdata_id(e) for e in elev_doc.modelspace() if e.dxf.get("layer") == "HATCH"}
    for req in ("W0_S", "W1_S", "RP_S", "WIN_GF", "FRENCH_GF"):
        if req not in dxf_hatch_ents:
            fail(f"elevation DXF HATCH layer missing {req!r}; got {sorted(dxf_hatch_ents)}")

    # 2. Section looking +y from y = -0.5 (hidden=off): verifies Opening occlusion in Section views!
    sec_front = export_all(b, d, "section:-1,-0.5,11,-0.5;hidden=off", "sec_front")
    _, sf_l, _ = parse_svg(sec_front["svg"])
    sf_leaked = set(sf_l["PROJECTION"]["segs"]) & interior_ids
    if sf_leaked:
        fail(f"section:-1,-0.5,11,-0.5;hidden=off leaked interior entities through closed openings: {sorted(sf_leaked)}")
    if "SITE" in sf_l["PROJECTION"]["segs"] or "SITE" in sf_l["HIDDEN"]["segs"]:
        fail("section leaked SITE projected box lines")

    # 3. Cross-section cutting building & terrain at x = 5.0
    sec_cut = export_all(b, d, "section:5.0,-1.0,5.0,8.0", "sec_cut")
    _, sc_l, sc_txt = parse_svg(sec_cut["svg"])
    if "SITE" in sc_l["PROJECTION"]["segs"] or "SITE" in sc_l["HIDDEN"]["segs"]:
        fail("cross-section leaked SITE projected box lines")
    if "SITE" not in sc_l["CUT"]["segs"] or "SITE" not in sc_l["HATCH"]["segs"]:
        fail("cross-section missing SITE grade line or earth-cut hatch")
    for want in ("Ground Floor +0.000", "First Floor +3.000", "L2 +6.000"):
        if want not in " ".join(sc_txt):
            fail(f"cross-section SVG missing datum {want!r}; got {sc_txt}")
    sc_doc = check_dxf_audit(sec_cut["dxf"])
    if not any(e.dxftype() == "HATCH" and dxf_xdata_id(e) == "SITE" and e.dxf.get("pattern_name", "").upper() == "EARTH" for e in sc_doc.modelspace()):
        fail("cross-section DXF missing EARTH HATCH for SITE")

    # 4. Ground floor plan (UP arrow + break line + SectionMarker A/A201 & B)
    p0 = export_all(b, d, "plan:L0@1.2", "plan_l0")
    _, p0_l, p0_txt = parse_svg(p0["svg"])
    if "UP" not in p0_txt:
        fail(f"plan:L0@1.2 SVG missing 'UP' label; got {p0_txt}")
    if "SF1" not in p0_l["HIDDEN"]["segs"]:
        fail("plan:L0@1.2 missing dashed overhead treads on HIDDEN for SF1")

    # 5. Upper floor plan (DN arrow + descending treads + SO_STAIR void cross + SectionMarker)
    p1 = export_all(b, d, "plan:L1@1.2", "plan_l1")
    _, p1_l, p1_txt = parse_svg(p1["svg"])
    if "DN" not in p1_txt:
        fail(f"plan:L1@1.2 SVG missing 'DN' label; got {p1_txt}")
    if "UP" in p1_txt:
        fail("plan:L1@1.2 should emit 'DN' (not 'UP') for descending stair SF1")
    if len(p1_l["SYMBOL"]["segs"].get("SF1", [])) < 15:
        fail(f"plan:L1@1.2 missing descending treads for SF1 (got {len(p1_l['SYMBOL']['segs'].get('SF1', []))} segs)")
    # SO_STAIR void cross: 4 boundary edges + 2 diagonal cross lines connecting opposite corners
    void_segs = p1_l["SYMBOL"]["segs"].get("SO_STAIR", [])
    diag_void = [s for s in void_segs if abs(s[1][0] - s[0][0]) > 5.0 and abs(s[1][1] - s[0][1]) > 15.0]
    if len(diag_void) < 2:
        fail(f"plan:L1@1.2 SO_STAIR missing 2 diagonal void cross lines (got {len(diag_void)} diag out of {len(void_segs)} segs)")

    # SectionMarker A / A201 & B verified across SVG, DXF, PDF on both plans
    for stem, paths, (_, pl_l, pl_txt) in [("plan:L0@1.2", p0, parse_svg(p0["svg"])), ("plan:L1@1.2", p1, parse_svg(p1["svg"]))]:
        for tok in ("A", "A201", "B"):
            if tok not in pl_txt:
                fail(f"{stem} SVG missing SectionMarker text {tok!r}; got {pl_txt}")
        sm_a_segs = pl_l["ANNOTATION"]["segs"].get("SM_A", [])
        if len(sm_a_segs) < 6:
            fail(f"{stem} SM_A missing chain/dashed cut line segments (got {len(sm_a_segs)})")
        sm_a_circles = [c for c in pl_l["ANNOTATION"]["circles"] if c[0] == "SM_A"]
        if len(sm_a_circles) != 2 or not all(c[4] == "#ffffff" for c in sm_a_circles):
            fail(f"{stem} SM_A expected 2 white-filled callout bubbles, got {sm_a_circles}")
        sm_a_polys = pl_l["ANNOTATION"]["filled_polys"].get("SM_A", [])
        if len(sm_a_polys) < 2:
            fail(f"{stem} SM_A missing filled directional view arrow triangles")
        # Direction "right" on (5,-1.5)->(5,8.5) points +x (larger x tip)
        for fill_col, tri_segs in sm_a_polys:
            xs = [p[0] for s in tri_segs for p in s]
            # Tip should extend right of the corresponding bubble center.
            if max(xs) <= sm_a_circles[0][1] + sm_a_circles[0][3]:
                fail(f"{stem} SM_A direction='right' arrow did not point +x")

        doc = check_dxf_audit(paths["dxf"])
        dt = "\n".join(dxf_texts(doc))
        for tok in ("A", "A201", "B"):
            if tok not in dt:
                fail(f"{stem} DXF missing SectionMarker text {tok!r}")
        if stem == "plan:L1@1.2" and "DN" not in dt:
            fail(f"{stem} DXF missing 'DN'")
        if stem == "plan:L0@1.2" and "UP" not in dt:
            fail(f"{stem} DXF missing 'UP'")
        pt = pdf_text(paths["pdf"])
        for tok in ("A", "A201", "B"):
            if tok not in pt:
                fail(f"{stem} PDF missing SectionMarker text {tok!r}; got {pt!r}")
        if stem == "plan:L1@1.2" and "DN" not in pt:
            fail(f"{stem} PDF missing 'DN'; got {pt!r}")
        if stem == "plan:L0@1.2" and "UP" not in pt:
            fail(f"{stem} PDF missing 'UP'; got {pt!r}")

    print("T17.1 check: all assertions passed")


if __name__ == "__main__":
    main()
