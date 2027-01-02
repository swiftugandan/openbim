"""T24.1 oracle: Two-pass unified 1-to-N `bim sheet` scale resolution, ISO 129-1 vertical dims,
deduplicated elevation chains, smart small-room tags, collision solver, table pagination,
`Site.display_units` (`mm`/`m`/`ft-in`), `detail:` crops + `DetailMarker`, and DXF `BLOCK`/`INSERT`
+ Paper Space `LAYOUT` tabs validated with `ezdxf`.

Usage: python -I -B judges/T24.1/check.py <bim> <repo-root>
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

BIM = sys.argv[1]
ROOT = sys.argv[2]
TMP = tempfile.mkdtemp(prefix="judge-t241-")
atexit.register(shutil.rmtree, TMP, True)

ISO_5455 = {1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0}
SVG_NS = "{http://www.w3.org/2000/svg}"


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def run(args, expect=0):
    p = subprocess.run([BIM, *args], capture_output=True, text=True, timeout=120)
    if p.returncode != expect:
        fail(f"bim {' '.join(args)} exited {p.returncode} (expected {expect}):\nstderr={p.stderr[:600]}\nstdout={p.stdout[:300]}")
    return p.stdout, p.stderr


def apply_ops(proj, ops):
    ops_path = os.path.join(TMP, f"ops-{os.path.basename(proj)}.json")
    with open(ops_path, "w", encoding="utf-8") as f:
        json.dump({"schema": 4, "ops": ops}, f)
    run(["init", proj])
    run(["apply", proj, ops_path])


def parse_rotation_deg(transform):
    if not transform:
        return 0.0
    m = re.search(r"rotate\(\s*([-+]?\d+(?:\.\d+)?)", transform)
    return float(m.group(1)) if m else 0.0


def parse_path_segments(d):
    toks = re.findall(r"[MmLlZzAa]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?", d or "")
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
                if math.dist(cur, start) > 1e-6:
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
            if math.dist(cur, nxt) > 1e-6:
                segs.append((cur, nxt))
            cur = nxt
        elif cmd in ("A", "a"):
            x, y = float(toks[i + 5]), float(toks[i + 6])
            i += 7
            cur = (x, y) if cmd == "A" else (cur[0] + x, cur[1] + y)
        else:
            i += 1
    return segs


def create(eid, kind, props):
    return {"op": "create", "id": eid, "kind": kind, "props": props}


def ref(eid):
    return {"ref": eid}


def rects_overlap(a, b, tol=0.25):
    return a[0] < b[2] - tol and a[2] > b[0] + tol and a[1] < b[3] - tol and a[3] > b[1] + tol


def check_svg_text_rotations(dim_group, label):
    """Assert every vertical dimension text in `dim_group` is rotated -90 deg (90 deg CCW)."""
    found_vert = 0
    for el in dim_group.iter(f"{SVG_NS}text"):
        txt = "".join(el.itertext()).strip()
        rot = parse_rotation_deg(el.get("transform", ""))
        if abs(rot) > 1.0:
            if abs(rot - (-90.0)) > 1.0:
                fail(f"{label}: expected vertical dim text {txt!r} rotated -90 deg (90 CCW), got {rot}")
            found_vert += 1
    return found_vert


def check_elev_no_dup_spans(svg_text, label):
    root = ET.fromstring(svg_text)
    dim_gs = [g for g in root.iter(f"{SVG_NS}g") if g.get("data-layer") == "DIMENSION" or g.get("id") == "DIMENSION"]
    if not dim_gs:
        fail(f"{label}: missing DIMENSION group in elevation SVG")
    spans = []
    for g in dim_gs:
        check_svg_text_rotations(g, label)
        for p in g.iter(f"{SVG_NS}path"):
            for a, b in parse_path_segments(p.get("d", "")):
                if abs(a[0] - b[0]) < 0.05 and abs(a[1] - b[1]) >= 3.0:
                    y0, y1 = min(a[1], b[1]), max(a[1], b[1])
                    spans.append((round(y0, 1), round(y1, 1), round(a[0], 1)))
    if not spans:
        fail(f"{label}: expected vertical elevation auto-dim spans")
    seen = {}
    for y0, y1, x in spans:
        key = (y0, y1)
        if key in seen and abs(seen[key] - x) > 0.5:
            fail(f"{label}: duplicate vertical span {key} emitted at both x={seen[key]} and x={x}")
        seen[key] = x
    print(f"  [ok] {label}: {len(spans)} unique vertical spans, 0 duplicates across tiers")


def main():
    # ------------------------------------------------------------------ 1. Build rich test project (metric mm)
    p_mm = os.path.join(TMP, "proj_mm")
    ops = [
        create("S0", "Site", {"name": "T241 Site", "display_units": "mm", "true_north_angle": 0.35}),
        create("L0", "Level", {"elevation": 0.0, "name": "Ground"}),
        create("L1", "Level", {"elevation": 3.0, "name": "First"}),
        create("L2", "Level", {"elevation": 6.0, "name": "Roof"}),
        create("MC", "Material", {"name": "concrete", "hatch_pattern": "concrete"}),
        create("MI", "Material", {"name": "insulation", "hatch_pattern": "insulation"}),
        create("WT", "WallType", {
            "layer_thickness": [0.2, 0.1],
            "layer_material": [ref("MC"), ref("MI")],
            "layer_role": ["core", "insulation"],
        }),
        create("W_S", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 10, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("W_E", "Wall", {"level": ref("L0"), "x1": 10, "y1": 0, "x2": 10, "y2": 6, "height": 3.0, "type": ref("WT")}),
        create("W_N", "Wall", {"level": ref("L0"), "x1": 10, "y1": 6, "x2": 0, "y2": 6, "height": 3.0, "type": ref("WT")}),
        create("W_W", "Wall", {"level": ref("L0"), "x1": 0, "y1": 6, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT")}),
        # Internal walls carving a small WC (1.2 m x 1.4 m) in bottom-left corner
        create("W_WC_E", "Wall", {"level": ref("L0"), "x1": 1.4, "y1": 0, "x2": 1.4, "y2": 1.6, "height": 3.0, "type": ref("WT")}),
        create("W_WC_N", "Wall", {"level": ref("L0"), "x1": 0, "y1": 1.6, "x2": 1.4, "y2": 1.6, "height": 3.0, "type": ref("WT")}),
        # Upper storey walls (for Tier 1/2 dedup test)
        create("W1_S", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 10, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("W1_N", "Wall", {"level": ref("L1"), "x1": 10, "y1": 6, "x2": 0, "y2": 6, "height": 3.0, "type": ref("WT")}),
        create("SL0", "Slab", {"level": ref("L0"), "boundary": [0, 0, 10, 0, 10, 6, 0, 6], "thickness": 0.2}),
        # Repeating identical doors (to verify DXF BLOCK reuse)
        create("D1", "Opening", {"host": ref("W_S"), "kind": "door", "offset": 2.0, "sill": 0.0, "width": 0.9, "height": 2.1, "swing": "left_in"}),
        create("D2", "Opening", {"host": ref("W_S"), "kind": "door", "offset": 4.5, "sill": 0.0, "width": 0.9, "height": 2.1, "swing": "left_in"}),
        create("WIN1", "Opening", {"host": ref("W_S"), "kind": "window", "offset": 6.5, "sill": 0.9, "width": 1.8, "height": 1.2}),
        create("G_A", "Grid", {"label": "A", "x1": 0, "y1": -1, "x2": 0, "y2": 7}),
        create("G_B", "Grid", {"label": "B", "x1": 10, "y1": -1, "x2": 10, "y2": 7}),
        create("SP_MAIN", "Space", {"level": ref("L0"), "x": 5.5, "y": 3.5, "name": "Living"}),
        create("SP_WC", "Space", {"level": ref("L0"), "x": 0.7, "y": 0.8, "name": "WC"}),
        create("DM1", "DetailMarker", {"label": "D1", "view": "plan:L0@1.2", "x": 1.6, "y": -0.4, "w": 1.8, "h": 1.6, "scale": 20, "sheet_ref": "A301"}),
        create("SM1", "SectionMarker", {"label": "A", "x1": 2, "y1": 3, "x2": 8, "y2": 3, "direction": "left", "sheet_ref": "A201"}),
    ]
    apply_ops(p_mm, ops)

    # ------------------------------------------------------------------ 2. ISO 129-1 vertical dims & elevation chain dedup
    elev_svg_path = os.path.join(TMP, "elev_auto.svg")
    run(["export", p_mm, "--format", "svg", "--view", "elevation:s,auto_dims=on", "--out", elev_svg_path])
    elev_svg = open(elev_svg_path, encoding="utf-8").read()
    check_elev_no_dup_spans(elev_svg, "elev_mm_with_openings")

    # Flat 2-storey box without openings (Tier 1 & Tier 2 would previously duplicate!)
    p_flat = os.path.join(TMP, "proj_flat")
    apply_ops(p_flat, [
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("L2", "Level", {"elevation": 6.0}),
        create("MC", "Material", {"name": "concrete"}),
        create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MC")], "layer_role": ["core"]}),
        create("W0", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 8, "y2": 0, "height": 3.0, "type": ref("WT")}),
        create("W1", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 8, "y2": 0, "height": 3.0, "type": ref("WT")}),
    ])
    flat_svg_path = os.path.join(TMP, "flat_elev.svg")
    run(["export", p_flat, "--format", "svg", "--view", "elevation:s,auto_dims=on", "--out", flat_svg_path])
    check_elev_no_dup_spans(open(flat_svg_path, encoding="utf-8").read(), "elev_flat_no_openings")

    # ------------------------------------------------------------------ 3. Small-room tag stays inside outer dim chains
    plan_svg_path = os.path.join(TMP, "plan_auto.svg")
    run(["export", p_mm, "--format", "svg", "--view", "plan:L0@1.2,auto_dims=on", "--out", plan_svg_path])
    plan_svg = open(plan_svg_path, encoding="utf-8").read()
    plan_root = ET.fromstring(plan_svg)
    dim_g = next(g for g in plan_root.iter(f"{SVG_NS}g") if g.get("id") == "DIMENSION")
    n_vert_plan = check_svg_text_rotations(dim_g, "plan_auto")
    if n_vert_plan == 0:
        fail("plan_auto: expected 90 CCW rotated vertical dimension text on West/East chains")
    dim_xs, dim_ys = [], []
    for p in dim_g.iter(f"{SVG_NS}path"):
        for a, b in parse_path_segments(p.get("d", "")):
            dim_xs.extend([a[0], b[0]])
            dim_ys.extend([a[1], b[1]])
    outer_dims = (min(dim_xs), min(dim_ys), max(dim_xs), max(dim_ys))
    ann_g = next(g for g in plan_root.iter(f"{SVG_NS}g") if g.get("id") == "ANNOTATION")
    wc_texts = [el for el in ann_g.iter(f"{SVG_NS}text") if el.get("data-entity") == "SP_WC"]
    if not wc_texts:
        fail("plan_auto: missing SP_WC room tag text")
    for el in wc_texts:
        x, y = float(el.get("x")), float(el.get("y"))
        if not (outer_dims[0] - 0.5 <= x <= outer_dims[2] + 0.5 and outer_dims[1] - 0.5 <= y <= outer_dims[3] + 0.5):
            fail(f"plan_auto: small-room tag SP_WC ({el.text!r}) at ({x:.1f}, {y:.1f}) shoved outside outer dim bounds {outer_dims}")
    # Also verify DetailMarker bubble D1 / A301 rendered on parent plan
    ann_all_text = " ".join("".join(el.itertext()) for el in ann_g.iter(f"{SVG_NS}text"))
    if "D1" not in ann_all_text or "A301" not in ann_all_text:
        fail(f"plan_auto: missing DetailMarker callout bubble D1/A301 in ANNOTATION: {ann_all_text!r}")
    print(f"  [ok] small-room tag SP_WC stays inside outer dim bounds; {n_vert_plan} vertical plan dims rotated -90°; DetailMarker D1/A301 rendered")

    # ------------------------------------------------------------------ 4. Enlarged detail:<view>@x,y,w,h crop
    det_svg_path = os.path.join(TMP, "detail.svg")
    run(["export", p_mm, "--format", "svg", "--view", "detail:plan:L0@1.2@1.6,-0.4,1.8,1.6;scale=20", "--out", det_svg_path])
    det_svg = open(det_svg_path, encoding="utf-8").read()
    det_root = ET.fromstring(det_svg)
    if not any(cp.get("id") == "detail-crop" for cp in det_root.iter(f"{SVG_NS}clipPath")):
        fail("detail.svg missing <clipPath id=\"detail-crop\">")
    # At 1:20 (50 mm/m), 1.8m x 1.6m crop + 2*10mm margin = 110 x 100 mm
    w_mm = float(det_root.get("width").rstrip("mm"))
    h_mm = float(det_root.get("height").rstrip("mm"))
    if abs(w_mm - 110.0) > 0.5 or abs(h_mm - 100.0) > 0.5:
        fail(f"detail.svg size {w_mm}x{h_mm}mm != expected 110x100mm for 1.8x1.6m @ 1:20")
    print("  [ok] detail:plan:L0@1.2@1.6,-0.4,1.8,1.6;scale=20 clipped enlarged SVG exact (110x100mm)")

    # Also test detail: on elevation
    det_elev_path = os.path.join(TMP, "detail_elev.dxf")
    run(["export", p_mm, "--format", "dxf", "--view", "detail:elevation:s@1.5,0,2.5,2.5;scale=25", "--out", det_elev_path])
    det_doc = ezdxf.readfile(det_elev_path)
    if det_doc.audit().has_errors:
        fail(f"detail_elev.dxf audit failed: {det_doc.audit().errors}")
    print("  [ok] detail:elevation:s DXF valid (0 audit errors)")

    # ------------------------------------------------------------------ 5. Display units: ft-in with Unicode fractions & m
    p_ft = os.path.join(TMP, "proj_ft")
    # 12'-6½" = 150.5 in = 3.8227 m exactly
    len_m = 150.5 * 0.0254
    apply_ops(p_ft, [
        create("S0", "Site", {"name": "US Site", "display_units": "ft-in"}),
        create("L0", "Level", {"elevation": 0.0, "name": "L0"}),
        create("L1", "Level", {"elevation": len_m, "name": "L1"}),
        create("MC", "Material", {"name": "concrete"}),
        create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MC")], "layer_role": ["core"]}),
        create("W_S", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": len_m, "y2": 0, "height": len_m, "type": ref("WT")}),
        create("W_E", "Wall", {"level": ref("L0"), "x1": len_m, "y1": 0, "x2": len_m, "y2": len_m, "height": len_m, "type": ref("WT")}),
        create("W_N", "Wall", {"level": ref("L0"), "x1": len_m, "y1": len_m, "x2": 0, "y2": len_m, "height": len_m, "type": ref("WT")}),
        create("W_W", "Wall", {"level": ref("L0"), "x1": 0, "y1": len_m, "x2": 0, "y2": 0, "height": len_m, "type": ref("WT")}),
        create("W1_S", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": len_m, "y2": 0, "height": 2.5, "type": ref("WT")}),
        create("SP1", "Space", {"level": ref("L0"), "x": 1.9, "y": 1.9, "name": "Office"}),
        create("P1", "Point", {"x": 0, "y": -0.5, "z": 0}),
        create("P2", "Point", {"x": len_m, "y": -0.5, "z": 0}),
        create("DIM1", "Dimension", {"a": ref("P1"), "b": ref("P2"), "view": "plan:L0@1.2"}),
    ])
    ft_plan_path = os.path.join(TMP, "ft_plan.svg")
    ft_elev_path = os.path.join(TMP, "ft_elev.svg")
    run(["export", p_ft, "--format", "svg", "--view", "plan:L0@1.2", "--out", ft_plan_path])
    run(["export", p_ft, "--format", "svg", "--view", "elevation:s", "--out", ft_elev_path])
    ft_plan = open(ft_plan_path, encoding="utf-8").read()
    ft_elev = open(ft_elev_path, encoding="utf-8").read()
    expected_ft = "12&apos;-6\u00bd&quot;"
    if expected_ft not in ft_plan and "12'-6\u00bd\"" not in ft_plan:
        fail(f"ft_plan.svg missing architectural ft-in dim 12'-6½\": {ft_plan[:1200]}")
    if "ft\u00b2" not in ft_plan:
        fail("ft_plan.svg missing ft² room area formatting")
    if "+12&apos;-6\u00bd&quot;" not in ft_elev and "+12'-6\u00bd\"" not in ft_elev:
        fail(f"ft_elev.svg missing datum elevation +12'-6½\"")
    # Confirm SI remains untouched in bim solve
    arch_out, _ = run(["solve", p_ft, "--trade", "arch", "--json"])
    arch_j = json.loads(arch_out)
    if abs(arch_j["rooms"][0]["area"] - (len_m - 0.2) ** 2) > 0.5:
        fail(f"SI room area corrupted under ft-in display_units: {arch_j['rooms'][0]}")
    # Confirm "m" mode
    p_m = os.path.join(TMP, "proj_m")
    apply_ops(p_m, [
        create("S0", "Site", {"name": "M Site", "display_units": "m"}),
        create("L0", "Level", {"elevation": 0.0}),
        create("P1", "Point", {"x": 0, "y": 0, "z": 0}),
        create("P2", "Point", {"x": len_m, "y": 0, "z": 0}),
        create("DIM1", "Dimension", {"a": ref("P1"), "b": ref("P2"), "view": "plan:L0@1.2"}),
    ])
    m_plan_path = os.path.join(TMP, "m_plan.svg")
    run(["export", p_m, "--format", "svg", "--view", "plan:L0@1.2", "--out", m_plan_path])
    if "3.82 m" not in open(m_plan_path, encoding="utf-8").read():
        fail("m_plan.svg missing '3.82 m' display_units formatting")
    print("  [ok] display_units: ft-in (12'-6½\", ft², +12'-6½\"), m (3.82 m), and untouched SI verified")

    # ------------------------------------------------------------------ 6. Unified 1-to-N sheet set + two-pass scale + table pagination + DXF blocks/layouts
    kn_rows = [[f"KN-{i:02d}", f"Specification note item number {i:02d}"] for i in range(1, 26)]
    sheet_set_spec = {
        "sheets": [
            {
                "size": "A3",
                "viewports": [
                    {"view": "plan:L0@1.2,auto_dims=on", "scale": "auto", "x": 14, "y": 110, "w": 220, "h": 170, "title": "Ground Plan"},
                    {"view": "plan:L0@1.2", "scale": 50, "x": 240, "y": 110, "w": 166, "h": 170, "title": "Enlarged Plan"},
                ],
                "tables": [
                    {"source": "keynotes", "title": "LONG KEYNOTES", "x": 14, "y": 14, "w": 100, "h": 26, "columns": ["Key", "Note"], "rows": kn_rows},
                ],
                "title": {"project": "T241 Demo", "drawing": "Plans & Keynotes", "number": "A101", "scale": "AUTO"},
            },
            {
                "size": "A3",
                "viewports": [
                    {"view": "elevation:s,auto_dims=on", "scale": "auto", "x": 14, "y": 90, "w": 392, "h": 190, "title": "South Elevation"},
                ],
                "title": {"project": "T241 Demo", "drawing": "South Elevation", "number": "A201", "scale": "AUTO"},
            },
            {
                "size": "A3",
                "viewports": [
                    {"view": "detail:plan:L0@1.2@1.6,-0.4,1.8,1.6", "scale": "auto", "x": 14, "y": 90, "w": 220, "h": 180, "title": "Door Detail D1"},
                ],
                "title": {"project": "T241 Demo", "drawing": "Detail D1", "number": "A301", "scale": "AUTO"},
            },
        ]
    }
    set_path = os.path.join(TMP, "sheet_set.json")
    with open(set_path, "w", encoding="utf-8") as f:
        json.dump(sheet_set_spec, f)

    set_svg_path = os.path.join(TMP, "set.svg")
    set_pdf_path = os.path.join(TMP, "set.pdf")
    set_dxf_path = os.path.join(TMP, "set.dxf")
    run(["sheet", p_mm, set_path, "--format", "svg", "--out", set_svg_path])
    run(["sheet", p_mm, set_path, "--format", "pdf", "--out", set_pdf_path])
    run(["sheet", p_mm, set_path, "--format", "dxf", "--out", set_dxf_path])

    set_svg = open(set_svg_path, encoding="utf-8").read()
    set_root = ET.fromstring(set_svg)
    sheet_count = int(set_root.get("data-sheet-count", "1"))
    if sheet_count < 4:
        fail(f"expected >= 4 sheets (A101 + paginated keynotes cont. + A201 + A301), got {sheet_count}")
    # Verify ZERO duplicate XML IDs
    ids = [el.get("id") for el in set_root.iter() if el.get("id")]
    if len(ids) != len(set(ids)):
        fail("duplicate XML IDs found in multi-sheet SVG")
    # Verify ALL 25 keynotes appear in SVG
    missing_svg = [f"KN-{i:02d}" for i in range(1, 26) if f"KN-{i:02d}" not in set_svg]
    if missing_svg:
        fail(f"set.svg dropped keynote rows: {missing_svg}")
    # Verify ISO 5455 scales and AUTO title block resolution
    for vp_g in [el for el in set_root.iter(f"{SVG_NS}g") if el.get("data-scale") is not None]:
        sc = float(vp_g.get("data-scale"))
        if sc not in ISO_5455:
            fail(f"viewport {vp_g.get('data-view')} resolved non-ISO-5455 scale 1:{sc}")
    # Verify two-pass exact resolved scale drafting: SectionMarker bubble radius matches on 1:100 and 1:50 viewports!
    s0 = next(el for el in set_root.iter(f"{SVG_NS}g") if el.get("id") == "sheet-0")
    sm_radii = []
    for vp_id in ("s0-vp0-ANNOTATION", "s0-vp1-ANNOTATION"):
        g = next((el for el in s0.iter(f"{SVG_NS}g") if el.get("id") == vp_id), None)
        if g is None:
            continue
        rs = [float(c.get("r")) for c in g.iter(f"{SVG_NS}circle") if c.get("data-entity") == "SM1"]
        if rs:
            sm_radii.append((vp_id, rs[0]))
    if len(sm_radii) != 2:
        fail(f"expected SM1 bubbles in both vp0 and vp1 to verify two-pass scale, got {sm_radii}")
    if abs(sm_radii[0][1] - sm_radii[1][1]) > 0.15:
        fail(f"two-pass scale drafting mismatch on SM1 bubble radii across scales: {sm_radii}")
    # Verify AUTO replaced in title block (no literal "AUTO" cell left)
    if ">AUTO<" in set_svg:
        fail("literal 'AUTO' remained unresolved in sheet title block SVG")
    # Verify vertical dimension rotation inside sheet SVG (A201)
    s_a201 = next(el for el in set_root.iter(f"{SVG_NS}g") if el.get("data-sheet-number") == "A201")
    a201_dims = [el for el in s_a201.iter(f"{SVG_NS}g") if el.get("data-layer") == "DIMENSION"]
    if not a201_dims or check_svg_text_rotations(a201_dims[0], "sheet_A201") == 0:
        fail("sheet A201 elevation missing -90 deg rotated vertical dimension text")

    # Verify PDF page count and all 25 keynote rows extractable
    reader = PdfReader(set_pdf_path)
    if len(reader.pages) != sheet_count:
        fail(f"set.pdf has {len(reader.pages)} pages, expected {sheet_count}")
    pdf_all_text = "\n".join((pg.extract_text() or "") for pg in reader.pages)
    missing_pdf = [f"KN-{i:02d}" for i in range(1, 26) if f"KN-{i:02d}" not in pdf_all_text]
    if missing_pdf:
        fail(f"set.pdf dropped keynote rows: {missing_pdf}")

    # Verify DXF with ezdxf: 0 audit errors, BLOCK/INSERT reuse, and Paper Space LAYOUT tab per sheet
    dxf_doc = ezdxf.readfile(set_dxf_path)
    aud = dxf_doc.audit()
    if aud.has_errors:
        fail(f"set.dxf audit failed with {len(aud.errors)} errors: {aud.errors[:5]}")
    paper_layouts = [lay for lay in dxf_doc.layouts if lay.name != "Model"]
    if len(paper_layouts) != sheet_count:
        fail(f"set.dxf has {len(paper_layouts)} Paper Space LAYOUT tabs ({[l.name for l in paper_layouts]}), expected {sheet_count}")
    custom_blocks = [b.name for b in dxf_doc.blocks if not b.name.startswith("*")]
    if "NORTH_ARROW" not in custom_blocks:
        fail(f"set.dxf missing NORTH_ARROW BLOCK definition (got {custom_blocks})")
    if not any(n.startswith("BLK_") for n in custom_blocks):
        fail(f"set.dxf missing repeating symbol BLK_* definitions (got {custom_blocks})")
    # Count INSERT references per block across model space and paper layouts
    block_refs = {}
    for lay in dxf_doc.layouts:
        if lay.name != "Model" and len(lay) == 0:
            fail(f"Paper Space LAYOUT tab {lay.name!r} is empty!")
        for e in lay:
            if e.dxftype() == "INSERT":
                nm = e.dxf.name
                block_refs[nm] = block_refs.get(nm, 0) + 1
    reused = {k: v for k, v in block_refs.items() if v >= 2}
    if not reused:
        fail(f"set.dxf has no reused BLOCK INSERT references: {block_refs}")
    # Check ALL 25 keynotes appear across Paper Space LAYOUT tabs
    dxf_paper_text = []
    for lay in paper_layouts:
        for e in lay:
            if e.dxftype() == "MTEXT":
                dxf_paper_text.append(e.plain_text())
            elif e.dxftype() == "TEXT":
                dxf_paper_text.append(e.dxf.text)
    joined_dxf_paper = "\n".join(dxf_paper_text)
    missing_dxf = [f"KN-{i:02d}" for i in range(1, 26) if f"KN-{i:02d}" not in joined_dxf_paper]
    if missing_dxf:
        fail(f"set.dxf Paper Space layouts dropped keynote rows: {missing_dxf}")
    # Check vertical dim MTEXT direction vector in A201 Paper Space layout
    a201_lay = next(lay for lay in paper_layouts if lay.name == "A201")
    rot_dims = 0
    for e in a201_lay:
        if e.dxftype() == "MTEXT" and e.dxf.layer == "DIMENSION":
            td = e.dxf.get("text_direction", (1.0, 0.0, 0.0))
            if abs(td[1] - 1.0) < 0.05 and abs(td[0]) < 0.05:
                rot_dims += 1
    if rot_dims == 0:
        fail("A201 Paper Space DXF layout missing 90 deg CCW rotated vertical DIMENSION MTEXT")

    print(f"  [ok] 1-to-N sheet set ({sheet_count} sheets): 0 dropped rows (SVG/PDF/DXF), exact two-pass scale {sm_radii}, "
          f"{len(paper_layouts)} Paper Space LAYOUT tabs, {len(custom_blocks)} BLOCKs, {len(reused)} reused, 0 ezdxf audit errors")

    # ------------------------------------------------------------------ 7. Overlap exit 1 + Oakridge House sheets
    bad_overlap = os.path.join(TMP, "overlap.json")
    with open(bad_overlap, "w", encoding="utf-8") as f:
        json.dump({
            "size": "A3",
            "viewports": [
                {"view": "plan:L0@1.2", "scale": 100, "x": 20, "y": 100, "w": 150, "h": 120},
                {"view": "elevation:s", "scale": 100, "x": 60, "y": 120, "w": 150, "h": 120},
            ],
        }, f)
    run(["sheet", p_mm, bad_overlap, "--format", "svg", "--out", os.path.join(TMP, "bad.svg")], expect=1)

    oak = os.path.join(ROOT, "examples", "oakridge-house")
    if os.path.isdir(oak):
        for name in ("A101.json", "A201.json"):
            sp = os.path.join(oak, "sheets", name)
            if os.path.isfile(sp):
                o_svg = os.path.join(TMP, f"oak-{name}.svg")
                o_dxf = os.path.join(TMP, f"oak-{name}.dxf")
                run(["sheet", oak, sp, "--format", "svg", "--out", o_svg])
                run(["sheet", oak, sp, "--format", "dxf", "--out", o_dxf])
                odoc = ezdxf.readfile(o_dxf)
                if odoc.audit().has_errors:
                    fail(f"Oakridge {name} DXF audit errors: {odoc.audit().errors[:5]}")
                # Run visual_oracles overlap check if available
                vo_path = os.path.join(ROOT, "judges", "visual_oracles.py")
                if os.path.isfile(vo_path):
                    import importlib.util
                    spec_m = importlib.util.spec_from_file_location("visual_oracles", vo_path)
                    vo = importlib.util.module_from_spec(spec_m)
                    sys.modules["visual_oracles"] = vo
                    spec_m.loader.exec_module(vo)
                    res = vo.check_no_svg_overlaps(open(o_svg, encoding="utf-8").read())
                    print(f"  [oracle] visual_oracles {name}: passed={res.passed} metric={res.metric} msg={res.message}")
                    if not res.passed:
                        fail(f"Oakridge {name} SVG overlap: {res.message}")
        print("  [ok] Oakridge House A101/A201 SVG & DXF built with 0 ezdxf audit errors")

    print("  [ok] all T24.1 checks passed")


if __name__ == "__main__":
    main()
