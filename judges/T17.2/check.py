"""T17.2 oracle: Smart annotation layout solver, white text halos (SVG/PDF/Canvas2D),
D01/W01 opening tags matching `bim solve --trade arch`, `auto_dims=on|off` (default off)
strictly outside chimney/footing/eave projections, and light grey (#8a94a0) dual-bubble GRID.

Usage: python -I -B judges/T17.2/check.py <bim>
"""
import atexit
import json
import math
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
TMP = tempfile.mkdtemp(prefix="judge-t172-")
atexit.register(shutil.rmtree, TMP, True)

SCALE = 10.0  # paper mm per model metre at 1:100
LAYERS = ("CUT", "PROJECTION", "HIDDEN", "HATCH", "DIMENSION", "ANNOTATION", "GRID", "SYMBOL")


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def text_advance_ratio(s):
    total = 0
    for ch in s:
        if ch in " .,/:;!Ift":
            total += 278
        elif ch in "ijl":
            total += 222
        elif ch in "-()r\u00b2\u00b3\u00b0":
            total += 333
        elif ch in "mM":
            total += 833
        elif ch in "W\u2014":
            total += 944
        elif ch == "w":
            total += 722
        else:
            total += 556
    return total / 1000.0


def parse_path_segments(d):
    toks = re.findall(r"[MmLlZzAaCc]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?", d or "")
    segs = []
    rings = []
    cur = (0.0, 0.0)
    start = (0.0, 0.0)
    cur_ring = []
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
                if len(cur_ring) >= 3:
                    rings.append(cur_ring)
                cur_ring = []
                cur = start
            continue
        if cmd in ("M", "m"):
            x, y = float(toks[i]), float(toks[i + 1])
            i += 2
            cur = (x, y) if cmd == "M" else (cur[0] + x, cur[1] + y)
            start = cur
            if len(cur_ring) >= 3:
                rings.append(cur_ring)
            cur_ring = [cur]
            cmd = "L" if cmd == "M" else "l"
        elif cmd in ("L", "l"):
            x, y = float(toks[i]), float(toks[i + 1])
            i += 2
            nxt = (x, y) if cmd == "L" else (cur[0] + x, cur[1] + y)
            if math.dist(cur, nxt) > 1e-9:
                segs.append((cur, nxt))
            cur = nxt
            cur_ring.append(cur)
        elif cmd in ("A", "a"):
            x, y = float(toks[i + 5]), float(toks[i + 6])
            i += 7
            cur = (x, y) if cmd == "A" else (cur[0] + x, cur[1] + y)
        elif cmd in ("C", "c"):
            x, y = float(toks[i + 4]), float(toks[i + 5])
            i += 6
            cur = (x, y) if cmd == "C" else (cur[0] + x, cur[1] + y)
        else:
            i += 1
    return segs, rings


def parse_rotation_deg(transform):
    if not transform:
        return 0.0
    m = re.search(r"rotate\(\s*([-+]?\d+(?:\.\d+)?)", transform)
    return float(m.group(1)) if m else 0.0


def text_bbox(el):
    txt = "".join(el.itertext())
    x = float(el.get("x", "0"))
    y = float(el.get("y", "0"))
    fs = float(el.get("font-size", "2.5"))
    anchor = el.get("text-anchor", "start")
    w = max(0.4, text_advance_ratio(txt)) * fs
    h = fs
    if anchor == "middle":
        dx0, dx1 = -w * 0.5, w * 0.5
    elif anchor == "end":
        dx0, dx1 = -w, 0.0
    else:
        dx0, dx1 = 0.0, w
    dy0, dy1 = -h * 0.5, h * 0.5
    deg = parse_rotation_deg(el.get("transform", ""))
    rad = math.radians(deg)
    ca, sa = math.cos(rad), math.sin(rad)
    xs, ys = [], []
    for lx, ly in ((dx0, dy0), (dx1, dy0), (dx1, dy1), (dx0, dy1)):
        xs.append(x + lx * ca - ly * sa)
        ys.append(y + lx * sa + ly * ca)
    return (min(xs), min(ys), max(xs), max(ys))


def rect_intersects(a, b, tol=0.05):
    return a[0] < b[2] - tol and a[2] > b[0] + tol and a[1] < b[3] - tol and a[3] > b[1] + tol


def rect_intersects_seg(r, p0, p1):
    x0, y0, x1, y1 = r
    dx, dy = p1[0] - p0[0], p1[1] - p0[1]
    t0, t1 = 0.0, 1.0
    for p, q in ((-dx, p0[0] - x0), (dx, x1 - p0[0]), (-dy, p0[1] - y0), (dy, y1 - p0[1])):
        if abs(p) <= 1e-12:
            if q < 0.0:
                return False
        else:
            rv = q / p
            if p < 0.0:
                if rv > t1:
                    return False
                t0 = max(t0, rv)
            else:
                if rv < t0:
                    return False
                t1 = min(t1, rv)
    return t0 <= t1


def point_in_rings(rings, pt):
    px, py = pt
    odd = False
    for ring in rings:
        n = len(ring)
        for i in range(n):
            a, b = ring[i], ring[(i + 1) % n]
            if (a[1] > py) != (b[1] > py):
                x = a[0] + (py - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
                if px < x:
                    odd = not odd
    return odd


def parse_svg(path):
    tree = ET.parse(path)
    root = tree.getroot()
    layers = {}
    for g in root:
        if g.tag.split("}")[-1] != "g":
            continue
        lid = g.get("id")
        if lid not in LAYERS:
            continue
        entry = {
            "stroke": g.get("stroke", ""),
            "paths": [],
            "circles": [],
            "texts": [],
        }
        for el in g:
            tag = el.tag.split("}")[-1]
            ent = el.get("data-entity", "")
            if tag == "path":
                segs, rings = parse_path_segments(el.get("d", ""))
                entry["paths"].append((ent, segs, rings, el.attrib))
            elif tag == "circle":
                entry["circles"].append((
                    ent,
                    float(el.get("cx", "0")),
                    float(el.get("cy", "0")),
                    float(el.get("r", "0")),
                    el.attrib,
                ))
            elif tag == "text":
                txt = "".join(el.itertext()).strip()
                entry["texts"].append((ent, txt, text_bbox(el), el.attrib))
        layers[lid] = entry
    return root, layers


def check_text_halos_svg(layers, label):
    count = 0
    for lid, entry in layers.items():
        for ent, txt, _, attrs in entry["texts"]:
            count += 1
            po = attrs.get("paint-order", "")
            stroke = attrs.get("stroke", "").lower()
            sw = float(attrs.get("stroke-width", "0"))
            if "stroke" not in po:
                fail(f"{label} SVG text {txt!r} ({lid}/{ent}) missing paint-order='stroke' halo: {attrs}")
            if stroke not in ("#ffffff", "#fff", "white"):
                fail(f"{label} SVG text {txt!r} ({lid}/{ent}) halo stroke={stroke!r}, want white")
            if sw <= 0.1:
                fail(f"{label} SVG text {txt!r} ({lid}/{ent}) halo stroke-width={sw} too small")
    if count == 0:
        fail(f"{label} SVG contained no <text> elements")


def check_no_collisions_plan(layers, furniture_ents, opening_ents, stair_ents, label):
    # Obstacles: CUT polygons + segments, Furniture symbol segments
    cut_segs = []
    cut_rings_list = []
    for ent, segs, rings, _ in layers["CUT"]["paths"]:
        cut_segs.extend((ent, s) for s in segs)
        if rings:
            cut_rings_list.append((ent, rings))

    furn_segs = []
    for ent, segs, _, _ in layers["SYMBOL"]["paths"]:
        if ent in furniture_ents:
            furn_segs.extend((ent, s) for s in segs)

    # Opening tag bubbles on ANNOTATION
    tag_bubbles = [
        (ent, (cx - r, cy - r, cx + r, cy + r), cx, cy, r)
        for ent, cx, cy, r, _ in layers["ANNOTATION"]["circles"]
        if ent in opening_ents
    ]
    grid_bubbles = [
        (ent, (cx - r, cy - r, cx + r, cy + r))
        for ent, cx, cy, r, _ in layers["GRID"]["circles"]
    ]

    # Collect label boxes to check pairwise collisions (skip text centered inside its own bubble).
    placed_labels = []
    for ent, bx, _, _, _ in tag_bubbles:
        placed_labels.append((f"bubble:{ent}", ent, bx, "bubble"))

    for lid in ("ANNOTATION", "DIMENSION"):
        for ent, txt, bb, _ in layers[lid]["texts"]:
            # If text sits inside an opening bubble of the same entity, check the bubble instead.
            if lid == "ANNOTATION" and ent in opening_ents:
                if any(be == ent and rect_intersects(bb, bbb) for be, bbb, _, _, _ in tag_bubbles):
                    continue
            kind = "stair_lbl" if ent in stair_ents and txt in ("UP", "DN") else f"{lid}:{txt}"
            placed_labels.append((kind, ent, bb, lid))

    for ent, txt, bb, _ in layers["GRID"]["texts"]:
        if any(ge == ent and rect_intersects(bb, gbb) for ge, gbb in grid_bubbles):
            continue
        placed_labels.append((f"grid:{txt}", ent, bb, "GRID"))

    for ge, gbb in grid_bubbles:
        placed_labels.append((f"grid_bubble:{ge}", ge, gbb, "GRID"))

    # 1. No label/bubble collides with CUT walls/columns/chimneys or Furniture
    for kind, ent, bb, lid in placed_labels:
        if lid == "GRID":
            continue
        # Shrink slightly (0.15 mm) to allow flush touch without false positive
        inner = (bb[0] + 0.15, bb[1] + 0.15, bb[2] - 0.15, bb[3] - 0.15)
        for went, rings in cut_rings_list:
            cx, cy = 0.5 * (inner[0] + inner[2]), 0.5 * (inner[1] + inner[3])
            if point_in_rings(rings, (cx, cy)):
                fail(f"{label}: {kind} ({ent}) center inside CUT solid {went}: box={bb}")
        for went, (p0, p1) in cut_segs:
            if rect_intersects_seg(inner, p0, p1):
                fail(f"{label}: {kind} ({ent}) intersects CUT wall/solid {went}: box={bb}")
        for fent, (p0, p1) in furn_segs:
            if rect_intersects_seg(inner, p0, p1):
                fail(f"{label}: {kind} ({ent}) intersects furniture {fent}: box={bb}")

    # 2. Pairwise label/bubble collisions (ignore Space name + area lines of the same Space entity)
    for i in range(len(placed_labels)):
        k1, e1, b1, l1 = placed_labels[i]
        for j in range(i + 1, len(placed_labels)):
            k2, e2, b2, l2 = placed_labels[j]
            if e1 and e1 == e2 and l1 == "ANNOTATION" and l2 == "ANNOTATION":
                continue
            if rect_intersects(b1, b2, tol=0.25):
                fail(f"{label}: annotation collision between {k1} ({e1}) {b1} and {k2} ({e2}) {b2}")

    return tag_bubbles


def run_expect_fail(args, want_rc, desc):
    p = subprocess.run([BIM] + args, capture_output=True, text=True)
    if p.returncode != want_rc:
        fail(f"{desc}: got exit {p.returncode}, want {want_rc}; stderr={p.stderr}")


def main():
    b = Bim(BIM)
    d = b.project("p172")

    ops = [
        create("S0", "Site", {"name": "Plot", "display_units": "mm"}),
        create("L0", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        create("L1", "Level", {"elevation": 3.0, "name": "First Floor"}),
        create("M_BRICK", "Material", {"name": "brick", "base_color": "#b85038", "hatch_pattern": "brick", "join_priority": 750}),
        create("M_INS", "Material", {"name": "insulation", "base_color": "#f0e080", "hatch_pattern": "insulation", "join_priority": 700}),
        create("M_BLK", "Material", {"name": "block", "base_color": "#999999", "hatch_pattern": "concrete", "join_priority": 500}),
        create("M_TILE", "Material", {"name": "slate", "base_color": "#454a52"}),
        create("M_CONC", "Material", {"name": "concrete", "base_color": "#888888", "hatch_pattern": "concrete"}),
        create("M_FRM", "Material", {"name": "frame", "base_color": "#222222"}),
        create("M_LEAF", "Material", {"name": "leaf", "base_color": "#8b5a2b"}),
        create("M_GLS", "Material", {"name": "glass", "base_color": "#a8d8ff", "transmission": 0.8}),
        create("WT_EXT", "WallType", {
            "layer_thickness": [0.10, 0.08, 0.10],
            "layer_material": [ref("M_BRICK"), ref("M_INS"), ref("M_BLK")],
            "layer_role": ["cladding", "insulation", "core"],
        }),
        create("WT_INT", "WallType", {
            "layer_thickness": [0.12],
            "layer_material": [ref("M_BLK")],
            "layer_role": ["core"],
        }),
        # 10m x 7m multi-room ground floor
        create("W_S", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 10, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        create("W_E", "Wall", {"level": ref("L0"), "x1": 10, "y1": 0, "x2": 10, "y2": 7, "height": 3.0, "type": ref("WT_EXT")}),
        create("W_N", "Wall", {"level": ref("L0"), "x1": 10, "y1": 7, "x2": 0, "y2": 7, "height": 3.0, "type": ref("WT_EXT")}),
        create("W_W", "Wall", {"level": ref("L0"), "x1": 0, "y1": 7, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT_EXT")}),
        # Interior walls: split x=6.8 (Living left, Hall/WC right); horizontal wall at y=5.4 inside right side for tight WC
        create("W_MID", "Wall", {"level": ref("L0"), "x1": 6.8, "y1": 0, "x2": 6.8, "y2": 7, "height": 3.0, "type": ref("WT_INT")}),
        create("W_WC_S", "Wall", {"level": ref("L0"), "x1": 6.8, "y1": 5.5, "x2": 10, "y2": 5.5, "height": 3.0, "type": ref("WT_INT")}),
        create("W_WC_W", "Wall", {"level": ref("L0"), "x1": 8.6, "y1": 5.5, "x2": 8.6, "y2": 7, "height": 3.0, "type": ref("WT_INT")}),
        # Upper floor single wall + opening to verify multi-level global D01/W01 numbering
        create("W1_S", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 10, "y2": 0, "height": 2.6, "type": ref("WT_EXT")}),
        create("SL0", "Slab", {"level": ref("L0"), "boundary": [0, 0, 10, 0, 10, 7, 0, 7], "thickness": 0.2, "material": ref("M_CONC")}),
        # Chimney projection strictly west of wall W_W (x = -0.55..0.05, coping overhang 0.08 -> min_x = -0.63)
        create("CH1", "Chimney", {"level": ref("L0"), "height": 7.2, "x": -0.35, "y": 3.5, "width": 0.6, "depth": 1.1, "coping_overhang": 0.08, "material": ref("M_BRICK")}),
        # Porch footing strictly south of wall W_S (y down to -0.80)
        create("COL_PORCH", "Column", {"x": 2.0, "y": -0.4, "base": ref("L0"), "top": ref("L1"), "section_b": 0.25, "section_h": 0.25, "material": ref("M_CONC")}),
        create("FND_PORCH", "Foundation", {"kind": "pad", "host": ref("COL_PORCH"), "width": 0.8, "depth": 0.6, "thickness": 0.3, "material": ref("M_CONC")}),
        # Gable Roof with generous eave overhangs (x in [-0.7, 10.7], y in [-0.7, 7.7], soffit 0.15 -> [-0.85, 10.85] x [-0.85, 7.85])
        create("RF1", "Roof", {"level": ref("L1"), "soffit_width": 0.15, "material": ref("M_TILE")}),
        create("RP_S", "RoofPlane", {"roof": ref("RF1"), "boundary": [-0.7, -0.7, 10.7, -0.7, 10.7, 3.5, -0.7, 3.5], "slope": 0.5, "angle": math.pi / 2, "thickness": 0.25, "base": -0.2}),
        create("RP_N", "RoofPlane", {"roof": ref("RF1"), "boundary": [-0.7, 3.5, 10.7, 3.5, 10.7, 7.7, -0.7, 7.7], "slope": 0.5, "angle": -math.pi / 2, "thickness": 0.25, "base": 1.9}),
        # Doors & windows, including one explicit tag ("W-EX") on WIN_L1
        create("D_MAIN", "Opening", {"host": ref("W_S"), "kind": "door", "offset": 1.4, "sill": 0.0, "width": 0.9, "height": 2.1, "swing": "left_in", "frame_material": ref("M_FRM"), "leaf_material": ref("M_LEAF")}),
        create("WIN_LIVING", "Opening", {"host": ref("W_S"), "kind": "window", "offset": 3.5, "sill": 0.9, "width": 1.8, "height": 1.2, "mullions_x": 1, "frame_material": ref("M_FRM"), "glass_material": ref("M_GLS")}),
        create("WIN_N", "Opening", {"host": ref("W_N"), "kind": "window", "offset": 5.0, "sill": 0.9, "width": 1.6, "height": 1.2, "frame_material": ref("M_FRM"), "glass_material": ref("M_GLS")}),
        create("D_WC", "Opening", {"host": ref("W_WC_S"), "kind": "door", "offset": 2.0, "sill": 0.0, "width": 0.75, "height": 2.0, "swing": "left_out", "frame_material": ref("M_FRM"), "leaf_material": ref("M_LEAF")}),
        create("WIN_L1", "Opening", {"host": ref("W1_S"), "kind": "window", "tag": "W-EX", "offset": 2.0, "sill": 0.9, "width": 1.4, "height": 1.2, "frame_material": ref("M_FRM"), "glass_material": ref("M_GLS")}),
        create("D_L1", "Opening", {"host": ref("W1_S"), "kind": "door", "offset": 6.0, "sill": 0.0, "width": 0.9, "height": 2.1, "frame_material": ref("M_FRM"), "leaf_material": ref("M_LEAF")}),
        # Stair in Hall
        create("ST", "Stair", {"base": ref("L0"), "top": ref("L1"), "material": ref("M_CONC")}),
        create("SF1", "StairFlight", {"stair": ref("ST"), "x": 7.6, "y": 1.0, "z": 0.0, "angle": math.pi / 2, "width": 0.95, "riser_count": 10, "tread": 0.27}),
        # Furniture templates: sofa & table in Living Room (placed right over authored Space point to force smart placement!), WC fixture in tight WC
        create("PROD_SOFA", "Product", {"catalog": "cat", "sku": "S1", "category": "furniture", "name": "Sofa", "geometry_template": "sofa", "size": [2.4, 0.95, 0.85]}),
        create("PROD_TBL", "Product", {"catalog": "cat", "sku": "T1", "category": "furniture", "name": "Table", "geometry_template": "table", "size": [1.2, 0.7, 0.45]}),
        create("PROD_WC", "Product", {"catalog": "cat", "sku": "WC1", "category": "sanitary", "name": "WC", "geometry_template": "wc", "size": [0.42, 0.68, 0.78]}),
        create("FURN_SOFA", "Furniture", {"level": ref("L0"), "x": 3.2, "y": 3.5, "angle": 0.0, "product": ref("PROD_SOFA")}),
        create("FURN_TBL", "Furniture", {"level": ref("L0"), "x": 3.2, "y": 2.2, "angle": 0.0, "product": ref("PROD_TBL")}),
        create("FURN_WC", "Furniture", {"level": ref("L0"), "x": 9.3, "y": 6.45, "angle": 0.0, "product": ref("PROD_WC")}),
        # Spaces: Living Room authored right on top of sofa (solver must move it cleanly!), tight WC (must use elbow leader fallback!)
        create("SP_LIV", "Space", {"level": ref("L0"), "x": 3.2, "y": 3.5, "name": "Living Room", "use": "living"}),
        create("SP_WC", "Space", {"level": ref("L0"), "x": 9.3, "y": 6.2, "name": "WC", "use": "bathroom"}),
        # Grids covering all 3 bubble modes: default ("both"), explicit "start", explicit "end"
        create("G_A", "Grid", {"label": "A", "x1": 0.0, "y1": -1.5, "x2": 0.0, "y2": 8.5}),  # default -> both
        create("G_B", "Grid", {"label": "B", "x1": 10.0, "y1": -1.5, "x2": 10.0, "y2": 8.5, "bubbles": "start"}),
        create("G_1", "Grid", {"label": "1", "x1": -1.5, "y1": 0.0, "x2": 11.5, "y2": 0.0, "bubbles": "end"}),
        # One authored Dimension (only dim present when auto_dims=off)
        create("P1", "Point", {"x": 0.0, "y": 0.0}),
        create("P2", "Point", {"x": 10.0, "y": 0.0}),
        create("DIM_MAN", "Dimension", {"a": ref("P1"), "b": ref("P2"), "view": "plan:L0@1.2", "offset": -1.8}),
    ]
    b.apply(d, ops_doc(*ops, schema=3))

    # Reject invalid auto_dims options (exit 2)
    run_expect_fail(["export", d, "--format", "svg", "--view", "plan:L0@1.2", "--auto-dims", "bogus", "--out", os.path.join(TMP, "x.svg")], 2, "bad --auto-dims")
    run_expect_fail(["export", d, "--format", "svg", "--view", "plan:L0@1.2;auto_dims=maybe", "--out", os.path.join(TMP, "x.svg")], 2, "bad inline auto_dims")

    # Fetch authoritative opening tags from `bim solve --trade arch --json`
    arch_res = json.loads(b.run(["solve", d, "--trade", "arch", "--json"]).stdout)
    expected_tags = {o["id"]: o["tag"] for o in arch_res["openings"]}
    if expected_tags.get("WIN_L1") != "W-EX":
        fail(f"expected WIN_L1 explicit tag 'W-EX', got {expected_tags}")

    plan_off = os.path.join(TMP, "plan_off.svg")
    plan_default = os.path.join(TMP, "plan_default.svg")
    plan_on = os.path.join(TMP, "plan_on.svg")
    plan_on_cli = os.path.join(TMP, "plan_on_cli.svg")
    plan_l1 = os.path.join(TMP, "plan_l1.svg")
    plan_dxf = os.path.join(TMP, "plan_on.dxf")
    plan_pdf = os.path.join(TMP, "plan_on.pdf")
    elev_off = os.path.join(TMP, "elev_off.svg")
    elev_on = os.path.join(TMP, "elev_on.svg")
    elev_pdf = os.path.join(TMP, "elev_on.pdf")

    b.run(["export", d, "--format", "svg", "--view", "plan:L0@1.2", "--out", plan_default])
    b.run(["export", d, "--format", "svg", "--view", "plan:L0@1.2;auto_dims=off", "--out", plan_off])
    b.run(["export", d, "--format", "svg", "--view", "plan:L0@1.2;auto_dims=on", "--out", plan_on])
    b.run(["export", d, "--format", "svg", "--view", "plan:L0@1.2", "--auto-dims", "on", "--out", plan_on_cli])
    b.run(["export", d, "--format", "svg", "--view", "plan:L1@1.2", "--out", plan_l1])
    b.run(["export", d, "--format", "dxf", "--view", "plan:L0@1.2;auto_dims=on", "--out", plan_dxf])
    b.run(["export", d, "--format", "pdf", "--view", "plan:L0@1.2;auto_dims=on", "--out", plan_pdf])
    b.run(["export", d, "--format", "svg", "--view", "elevation:s", "--out", elev_off])
    b.run(["export", d, "--format", "svg", "--view", "elevation:s;auto_dims=on", "--out", elev_on])
    b.run(["export", d, "--format", "pdf", "--view", "elevation:s;auto_dims=on", "--out", elev_pdf])

    # 1. Default auto_dims is OFF (identical to explicit auto_dims=off)
    with open(plan_default) as f1, open(plan_off) as f2:
        if f1.read() != f2.read():
            fail("default plan SVG differs from explicit auto_dims=off")
    with open(plan_on) as f1, open(plan_on_cli) as f2:
        if f1.read() != f2.read():
            fail("inline auto_dims=on differs from CLI --auto-dims on")

    _, lay_off = parse_svg(plan_off)
    _, lay_on = parse_svg(plan_on)
    _, lay_l1 = parse_svg(plan_l1)
    _, lay_elev_off = parse_svg(elev_off)
    _, lay_elev_on = parse_svg(elev_on)

    if len(lay_off["DIMENSION"]["texts"]) != 1:
        fail(f"auto_dims=off should emit ONLY the 1 authored Dimension, got {len(lay_off['DIMENSION']['texts'])}")
    if len(lay_elev_off["DIMENSION"]["texts"]) != 0:
        fail(f"elevation auto_dims=off should emit 0 dimensions, got {len(lay_elev_off['DIMENSION']['texts'])}")

    # 2. Opening tags D01/W01 match `bim solve --trade arch` 100% (across BOTH L0 and L1!)
    l0_openings = {"D_MAIN", "WIN_LIVING", "WIN_N", "D_WC"}
    l1_openings = {"WIN_L1", "D_L1"}
    got_tags = {}
    for lay, subset in ((lay_on, l0_openings), (lay_l1, l1_openings)):
        for ent, txt, _, _ in lay["ANNOTATION"]["texts"]:
            if ent in subset:
                got_tags[ent] = txt
    if got_tags != expected_tags:
        fail(f"SVG opening tags mismatch vs bim solve --trade arch:\n  got:  {sorted(got_tags.items())}\n  want: {sorted(expected_tags.items())}")

    # 3. White text halos in SVG and PDF
    check_text_halos_svg(lay_on, "plan_on")
    check_text_halos_svg(lay_elev_on, "elev_on")
    for pdf_p, lbl in ((plan_pdf, "plan_on.pdf"), (elev_pdf, "elev_on.pdf")):
        raw = open(pdf_p, "rb").read().decode("latin1")
        if "1 g " not in raw or " re f Q" not in raw:
            fail(f"{lbl}: missing white filled text halo rect ('1 g ... re f Q') in PDF content stream")
        if "0.5412 0.5804 0.6275 RG" not in raw:
            fail(f"{lbl}: missing light drafting grey #8a94a0 stroke color on PDF GRID layer")
        reader = PdfReader(pdf_p)
        ptxt = "\n".join(p.extract_text() or "" for p in reader.pages)
        if lbl == "plan_on.pdf":
            for tok in ("Living Room", "m\u00b2", "WC", expected_tags["D_MAIN"], expected_tags["WIN_LIVING"]):
                if tok not in ptxt:
                    fail(f"{lbl}: extracted text missing {tok!r}; got {ptxt[:400]!r}")

    # 4. Light drafting grey GRID (#8a94a0, 0.13mm, dash-dot) & Grid.bubbles (both / start / end)
    if lay_on["GRID"]["stroke"].lower() != "#8a94a0":
        fail(f"SVG GRID stroke={lay_on['GRID']['stroke']!r}, want '#8a94a0'")
    grid_counts = {}
    for ent, cx, cy, r, attrs in lay_on["GRID"]["circles"]:
        grid_counts[ent] = grid_counts.get(ent, 0) + 1
        if float(attrs.get("stroke-width", "0")) != 0.13:
            fail(f"SVG GRID circle stroke-width={attrs.get('stroke-width')}, want 0.13")
    if grid_counts.get("G_A") != 2 or grid_counts.get("G_B") != 1 or grid_counts.get("G_1") != 1:
        fail(f"Grid bubble counts wrong for both/start/end: {grid_counts}")
    has_dashdot = any(
        "stroke-dasharray" in attrs and len(attrs["stroke-dasharray"].split()) >= 4
        for _, _, _, attrs in lay_on["GRID"]["paths"]
    )
    if not has_dashdot:
        fail("SVG GRID axis line missing dash-dot stroke-dasharray")

    # Verify start vs end bubble positions for G_B (y1=-1.5 -> start is smaller y_model = larger y_svg) and G_1 (x2=11.5 -> end is larger x_svg)
    g_b_ys = [cy for ent, cx, cy, r, _ in lay_on["GRID"]["circles"] if ent == "G_B"]
    g_b_line_ys = [p[1] for ent, segs, _, _ in lay_on["GRID"]["paths"] if ent == "G_B" for seg in segs for p in seg]
    if not (g_b_ys[0] > max(g_b_line_ys)):
        fail(f"G_B (bubbles='start') bubble cy={g_b_ys[0]} should be below start end {max(g_b_line_ys)} in y-down SVG")
    g_1_xs = [cx for ent, cx, cy, r, _ in lay_on["GRID"]["circles"] if ent == "G_1"]
    g_1_line_xs = [p[0] for ent, segs, _, _ in lay_on["GRID"]["paths"] if ent == "G_1" for seg in segs for p in seg]
    if not (g_1_xs[0] > max(g_1_line_xs)):
        fail(f"G_1 (bubbles='end') bubble cx={g_1_xs[0]} should be right of end {max(g_1_line_xs)}")

    # DXF oracle check (ezdxf)
    dxf_doc = ezdxf.readfile(plan_dxf)
    aud = dxf_doc.audit()
    if aud.has_errors:
        fail(f"ezdxf audit errors in plan_on.dxf: {aud.errors}")
    glayer = dxf_doc.layers.get("GRID")
    if glayer.dxf.true_color != 0x8A94A0:
        fail(f"DXF GRID true_color={hex(glayer.dxf.true_color)}, want 0x8a94a0")
    if glayer.dxf.lineweight != 13:
        fail(f"DXF GRID lineweight={glayer.dxf.lineweight}, want 13 (0.13mm)")
    if glayer.dxf.linetype.upper() != "DASHDOT":
        fail(f"DXF GRID linetype={glayer.dxf.linetype!r}, want 'DASHDOT'")
    dxf_grid_circles = [e for e in dxf_doc.modelspace() if e.dxftype() == "CIRCLE" and e.dxf.layer == "GRID"]
    if len(dxf_grid_circles) != 4:
        fail(f"DXF GRID circle count={len(dxf_grid_circles)}, want 4 (G_A:2 + G_B:1 + G_1:1)")

    # 5. ZERO annotation collisions on plan_off, plan_on, and elev_on
    furniture_ents = {"FURN_SOFA", "FURN_TBL", "FURN_WC"}
    stair_ents = {"SF1"}
    check_no_collisions_plan(lay_off, furniture_ents, l0_openings, stair_ents, "plan_off")
    check_no_collisions_plan(lay_on, furniture_ents, l0_openings, stair_ents, "plan_on")

    # Tight WC MUST have emitted an elbow leader line on ANNOTATION
    wc_leaders = [segs for ent, segs, _, _ in lay_on["ANNOTATION"]["paths"] if ent == "SP_WC"]
    if not wc_leaders or sum(len(s) for s in wc_leaders) < 2:
        fail(f"Tight room SP_WC should emit an elbow leader line (>= 2 segments) on ANNOTATION, got {wc_leaders}")

    # Living Room label MUST have moved off the sofa center (check it doesn't intersect FURN_SOFA)
    # Already enforced by check_no_collisions_plan above!

    # 6. auto_dims=on plan: 3-tier exterior chains on all 4 sides strictly outside chimney, footing, & eave projections
    # Compute SVG coordinates of building shell walls to establish exact model->SVG mapping
    ws_xs = [p[0] for ent, segs, _, _ in lay_on["CUT"]["paths"] if ent == "W_S" for seg in segs for p in seg]
    ws_ys = [p[1] for ent, segs, _, _ in lay_on["CUT"]["paths"] if ent == "W_S" for seg in segs for p in seg]
    wn_ys = [p[1] for ent, segs, _, _ in lay_on["CUT"]["paths"] if ent == "W_N" for seg in segs for p in seg]
    ww_xs = [p[0] for ent, segs, _, _ in lay_on["CUT"]["paths"] if ent == "W_W" for seg in segs for p in seg]
    we_xs = [p[0] for ent, segs, _, _ in lay_on["CUT"]["paths"] if ent == "W_E" for seg in segs for p in seg]
    wall_x0_svg = min(ww_xs)  # corresponds to x_model = -0.14 (wall outer face)
    wall_y0_svg = max(ws_ys)  # corresponds to y_model = -0.14 (south outer face, y-down)
    # Max exterior projections in model metres:
    # West: chimney x = -0.35 - 0.30 - 0.08 = -0.73; RoofPlane+soffit x = -0.85 -> SVG = wall_x0_svg - (-0.14 - (-0.85))*10
    # East: RoofPlane+soffit x = 10.85
    # South: RoofPlane+soffit y = -0.85 (footing y = -0.80)
    # North: RoofPlane+soffit y = 7.85
    origin_svg_x = wall_x0_svg - (-0.14) * SCALE
    origin_svg_y = wall_y0_svg + (-0.14) * SCALE  # SVG y = origin_svg_y - y_model * SCALE
    proj_west_svg = origin_svg_x + (-0.85) * SCALE
    proj_east_svg = origin_svg_x + 10.85 * SCALE
    proj_south_svg = origin_svg_y - (-0.85) * SCALE
    proj_north_svg = origin_svg_y - 7.85 * SCALE

    south_tier_ys = set()
    north_tier_ys = set()
    west_tier_xs = set()
    east_tier_xs = set()
    for ent, segs, _, _ in lay_on["DIMENSION"]["paths"]:
        if ent != "":
            continue  # skip manual DIM_MAN
        for p0, p1 in segs:
            mx = 0.5 * (p0[0] + p1[0])
            my = 0.5 * (p0[1] + p1[1])
            # Horizontal main dim line (spans across building x-range; skip horizontal witness lines of W/E chains)
            if abs(p0[1] - p1[1]) < 0.05 and abs(p1[0] - p0[0]) >= 3.0:
                if proj_west_svg <= mx <= proj_east_svg:
                    y = round(p0[1], 1)
                    if y > proj_south_svg + 0.5:
                        south_tier_ys.add(y)
                    elif y < proj_north_svg - 0.5:
                        north_tier_ys.add(y)
                    else:
                        fail(f"auto_dims horizontal dim line y={y} lies INSIDE exterior projection [{proj_north_svg:.1f}, {proj_south_svg:.1f}]")
            # Vertical main dim line (spans across building y-range; skip vertical witness lines of S/N chains)
            elif abs(p0[0] - p1[0]) < 0.05 and abs(p1[1] - p0[1]) >= 3.0:
                if proj_north_svg <= my <= proj_south_svg:
                    x = round(p0[0], 1)
                    if x < proj_west_svg - 0.5:
                        west_tier_xs.add(x)
                    elif x > proj_east_svg + 0.5:
                        east_tier_xs.add(x)
                    else:
                        fail(f"auto_dims vertical dim line x={x} lies INSIDE exterior projection [{proj_west_svg:.1f}, {proj_east_svg:.1f}]")

    for side, s in (("South", south_tier_ys), ("North", north_tier_ys), ("West", west_tier_xs), ("East", east_tier_xs)):
        if len(s) != 3:
            fail(f"plan auto_dims=on {side} side expected 3 distinct tier lines outside projections, got {len(s)}: {sorted(s)}")

    # Also verify no auto_dim text sits inside the exterior projection box
    for ent, txt, bb, _ in lay_on["DIMENSION"]["texts"]:
        if ent != "":
            continue
        if rect_intersects(bb, (proj_west_svg, proj_north_svg, proj_east_svg, proj_south_svg), tol=0.1):
            fail(f"auto_dims text {txt!r} {bb} overlaps exterior projection box")

    # 7. Elevation auto_dims=on: 3 vertical tiers strictly left of horizontal projections, zero overlaps
    elev_xs = [p[0] for ent, segs, _, _ in lay_elev_on["PROJECTION"]["paths"] for seg in segs for p in seg]
    elev_ys = [p[1] for ent, segs, _, _ in lay_elev_on["PROJECTION"]["paths"] for seg in segs for p in seg]
    elev_x_min = min(elev_xs)
    elev_y_min, elev_y_max = min(elev_ys), max(elev_ys)
    elev_tier_xs = set()
    for ent, segs, _, _ in lay_elev_on["DIMENSION"]["paths"]:
        if ent != "":
            continue
        for p0, p1 in segs:
            my = 0.5 * (p0[1] + p1[1])
            if abs(p0[0] - p1[0]) < 0.05 and abs(p1[1] - p0[1]) >= 3.0 and elev_y_min - 1.0 <= my <= elev_y_max + 1.0:
                x = round(p0[0], 1)
                if x < elev_x_min - 0.5:
                    elev_tier_xs.add(x)
                else:
                    fail(f"elevation auto_dims line x={x} is NOT strictly left of building min x={elev_x_min:.1f}")
    if len(elev_tier_xs) != 3:
        fail(f"elevation auto_dims=on expected 3 distinct vertical tiers, got {len(elev_tier_xs)}: {sorted(elev_tier_xs)}")
    # Elevation dim text must not collide with Level datums or each other
    elev_boxes = [(ent, txt, bb) for ent, txt, bb, _ in lay_elev_on["DIMENSION"]["texts"]]
    elev_boxes += [(ent, txt, bb) for ent, txt, bb, _ in lay_elev_on["ANNOTATION"]["texts"]]
    for i in range(len(elev_boxes)):
        e1, t1, b1 = elev_boxes[i]
        for j in range(i + 1, len(elev_boxes)):
            e2, t2, b2 = elev_boxes[j]
            if rect_intersects(b1, b2, tol=0.25):
                fail(f"elev_on text collision between {t1!r} ({e1}) {b1} and {t2!r} ({e2}) {b2}")

    # 8. Canvas2D bundled dist check (halo + light drafting grey #8a94a0)
    dist_bundle = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "packages", "web-viewport", "dist", "index.js")
    if not os.path.exists(dist_bundle):
        fail("missing packages/web-viewport/dist/index.js")
    bundle_src = open(dist_bundle).read()
    for tok in ("#8a94a0", "strokeText", "paintOrder"):
        if tok not in bundle_src:
            fail(f"packages/web-viewport/dist/index.js missing {tok!r}")

    print("T17.2 oracle: all checks passed")


if __name__ == "__main__":
    main()
