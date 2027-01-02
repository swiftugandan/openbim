"""T24.2 oracle: Compact built-in technical TTF, exact Unicode extraction via pypdf
(Latin accents, Greek, Cyrillic, CAD glyphs from default font; CJK & Arabic/RTL via
on-demand --font and spec.fonts[]), multi-page PDF 1.7 header/page count/bookmarks,
internal clickable /Link annotations resolving to target sheets, vector-clipped detail:
viewports, and Oakridge House v4 multi-sheet PDF booklet.

Usage: python -I -B judges/T24.2/check.py <bim> <repo-root>
"""
import atexit
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

from pypdf import PdfReader

sys.dont_write_bytecode = True

BIM = sys.argv[1]
ROOT = sys.argv[2]
TMP = tempfile.mkdtemp(prefix="judge-t242-")
atexit.register(shutil.rmtree, TMP, True)

PT = 72.0 / 25.4
CJK_FONT = "/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf"
ARABIC_FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def run(args, expect=0):
    p = subprocess.run([BIM, *args], capture_output=True, text=True, timeout=120)
    if p.returncode != expect:
        fail(
            f"bim {' '.join(args)} exited {p.returncode} (expected {expect}):\n"
            f"stderr={p.stderr[:800]}\nstdout={p.stdout[:300]}"
        )
    return p.stdout, p.stderr


def create(eid, kind, props):
    return {"op": "create", "id": eid, "kind": kind, "props": props}


def ref(eid):
    return {"ref": eid}


def apply_ops(proj, ops):
    ops_path = os.path.join(TMP, f"ops-{os.path.basename(proj)}.json")
    with open(ops_path, "w", encoding="utf-8") as f:
        json.dump({"schema": 4, "ops": ops}, f, ensure_ascii=False)
    run(["init", proj])
    run(["apply", proj, ops_path])


def check_header_and_xref(pdf_path):
    data = open(pdf_path, "rb").read()
    if not data.startswith(b"%PDF-1.7\n"):
        fail(f"{pdf_path}: missing %PDF-1.7 header, got {data[:16]!r}")
    return data


def flatten_outline(reader):
    items = []
    def walk(seq):
        for entry in seq:
            if isinstance(entry, list):
                walk(entry)
            else:
                page_idx = reader.get_destination_page_number(entry)
                items.append((str(entry.title), page_idx))
    walk(reader.outline)
    return items


def check_assets():
    assets_dir = os.path.join(ROOT, "crates", "bim-draw", "assets")
    if not os.path.isdir(assets_dir):
        fail(f"missing assets dir: {assets_dir}")
    ttf_files = [f for f in os.listdir(assets_dir) if f.lower().endswith((".ttf", ".otf"))]
    if not ttf_files:
        fail("no built-in TTF/OTF found in crates/bim-draw/assets/")
    total_bytes = 0
    for f in os.listdir(assets_dir):
        p = os.path.join(assets_dir, f)
        if os.path.isfile(p):
            sz = os.path.getsize(p)
            total_bytes += sz
            if f.lower().endswith((".ttf", ".otf")) and sz >= 400_000:
                fail(f"built-in font {f} is too large: {sz} bytes (must be < 400 KB)")
    if total_bytes >= 500_000:
        fail(f"crates/bim-draw/assets/ total size {total_bytes} bytes too large (multi-MB bloat)")
    lic = os.path.join(assets_dir, "LICENSE-DejaVu.txt")
    if not os.path.isfile(lic) or os.path.getsize(lic) < 200:
        fail("missing or incomplete crates/bim-draw/assets/LICENSE-DejaVu.txt")
    print(f"  assets OK: {ttf_files} ({total_bytes} bytes total)")


def check_builtin_unicode_and_injected_fonts():
    proj = os.path.join(TMP, "unicode_proj")
    ops = [
        create("S0", "Site", {"name": "Café ΩαβΔ", "display_units": "mm"}),
        create("L0", "Level", {"elevation": 0.0, "name": "План этажа"}),
        create("MC", "Material", {"name": "concrete"}),
        create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MC")], "layer_role": ["core"]}),
        create("W_S", "Wall", {"level": ref("L0"), "x1": 0.0, "y1": 0.0, "x2": 6.0, "y2": 0.0, "height": 3.0, "type": ref("WT")}),
        create("W_E", "Wall", {"level": ref("L0"), "x1": 6.0, "y1": 0.0, "x2": 6.0, "y2": 4.0, "height": 3.0, "type": ref("WT")}),
        create("W_N", "Wall", {"level": ref("L0"), "x1": 6.0, "y1": 4.0, "x2": 0.0, "y2": 4.0, "height": 3.0, "type": ref("WT")}),
        create("W_W", "Wall", {"level": ref("L0"), "x1": 0.0, "y1": 4.0, "x2": 0.0, "y2": 0.0, "height": 3.0, "type": ref("WT")}),
        create("SP1", "Space", {"level": ref("L0"), "x": 3.0, "y": 2.0, "name": "Café ΩαβΔ План этажа ±°∅²³½¼¾⅛"}),
    ]
    apply_ops(proj, ops)

    # 1. Default built-in font alone (NO --font) in bim export --format pdf
    exp_pdf = os.path.join(TMP, "export_builtin.pdf")
    run(["export", proj, "--format", "pdf", "--view", "plan:L0@1.2", "--out", exp_pdf])
    check_header_and_xref(exp_pdf)
    exp_text = PdfReader(exp_pdf).pages[0].extract_text() or ""
    must_builtin = ["Café", "ΩαβΔ", "План", "этажа", "±°∅", "²³", "½¼¾⅛"]
    missing = [tok for tok in must_builtin if tok not in exp_text]
    if missing:
        fail(f"export_builtin.pdf missing built-in Unicode tokens {missing}; got:\n{exp_text!r}")
    exp_raw = open(exp_pdf, "rb").read()
    if b"/Subtype /CIDFontType2" not in exp_raw or b"/ToUnicode" not in exp_raw:
        fail("export_builtin.pdf missing CIDFontType2 or /ToUnicode")
    print(f"  export built-in Unicode OK ({os.path.getsize(exp_pdf)} bytes)")

    # 2. Default built-in font alone in bim sheet --format pdf
    builtin_spec = {
        "size": "A3",
        "viewports": [{"view": "plan:L0@1.2", "scale": 100, "x": 15, "y": 120, "w": 180, "h": 140, "title": "План этажа ΩαβΔ"}],
        "tables": [{
            "source": "keynotes",
            "title": "CAD ±°∅",
            "x": 210, "y": 120, "w": 190, "h": 80,
            "columns": ["Symbol", "Note"],
            "rows": [
                ["KN1", "Café Résumé ΩαβΔ"],
                ["KN2", "План этажа ±°∅²³½¼¾⅛"],
            ],
        }],
        "title": {"project": "Café ΩαβΔ", "drawing": "План этажа ±°∅²³½¼¾⅛", "number": "U101", "scale": "AUTO"},
    }
    builtin_spec_path = os.path.join(TMP, "builtin_sheet.json")
    with open(builtin_spec_path, "w", encoding="utf-8") as f:
        json.dump(builtin_spec, f, ensure_ascii=False)
    builtin_pdf = os.path.join(TMP, "sheet_builtin.pdf")
    run(["sheet", proj, builtin_spec_path, "--format", "pdf", "--out", builtin_pdf])
    check_header_and_xref(builtin_pdf)
    r_bi = PdfReader(builtin_pdf)
    bi_text = r_bi.pages[0].extract_text() or ""
    for tok in must_builtin + ["Résumé", "U101"]:
        if tok not in bi_text:
            fail(f"sheet_builtin.pdf missing {tok!r}; got:\n{bi_text!r}")
    bi_outlines = flatten_outline(r_bi)
    if not any("U101" in t and "План этажа" in t and p == 0 for t, p in bi_outlines):
        fail(f"sheet_builtin.pdf outline missing Unicode U101 bookmark: {bi_outlines}")
    print(f"  sheet built-in Unicode OK ({os.path.getsize(builtin_pdf)} bytes)")

    # 3. On-demand font injection: CJK (ipag.ttf) + Arabic/RTL (DejaVuSans.ttf) via repeatable --font
    if not os.path.isfile(CJK_FONT):
        fail(f"missing CJK test font {CJK_FONT}")
    if not os.path.isfile(ARABIC_FONT):
        fail(f"missing Arabic test font {ARABIC_FONT}")

    cjk_phrase = "平面図 東京"
    ar_phrase = "مخطط الطابق"
    proj_inj = os.path.join(TMP, "inj_proj")
    ops_inj = list(ops[:-1]) + [
        create("SP1", "Space", {"level": ref("L0"), "x": 3.0, "y": 2.0, "name": f"{cjk_phrase} {ar_phrase}"}),
    ]
    apply_ops(proj_inj, ops_inj)

    exp_inj_pdf = os.path.join(TMP, "export_injected.pdf")
    run([
        "export", proj_inj, "--format", "pdf", "--view", "plan:L0@1.2",
        "--font", CJK_FONT, "--font", ARABIC_FONT, "--out", exp_inj_pdf,
    ])
    check_header_and_xref(exp_inj_pdf)
    inj_size = os.path.getsize(exp_inj_pdf)
    if inj_size > 1_000_000:
        fail(f"export_injected.pdf unexpectedly bloated ({inj_size} bytes) — subsetting failed?")
    inj_text = PdfReader(exp_inj_pdf).pages[0].extract_text() or ""
    if "平面図" not in inj_text or "東京" not in inj_text:
        fail(f"export_injected.pdf missing CJK text {cjk_phrase!r}; got:\n{inj_text!r}")
    if "مخطط" not in inj_text or "الطابق" not in inj_text:
        fail(f"export_injected.pdf missing Arabic/RTL text {ar_phrase!r}; got:\n{inj_text!r}")
    print(f"  export injected CJK+Arabic OK ({inj_size} bytes, extracted={inj_text.strip()!r})")

    # 4. Injected fonts via SheetSetSpec.fonts[] (relative/absolute) in bim sheet
    inj_spec = {
        "fonts": [CJK_FONT, ARABIC_FONT],
        "sheets": [{
            "size": "A3",
            "viewports": [{"view": "plan:L0@1.2", "scale": 100, "x": 15, "y": 120, "w": 180, "h": 140, "title": "平面図"}],
            "tables": [{
                "source": "keynotes",
                "title": "MULTILINGUAL",
                "x": 210, "y": 120, "w": 190, "h": 80,
                "columns": ["Lang", "Text"],
                "rows": [
                    ["JA", cjk_phrase],
                    ["AR", ar_phrase],
                    ["SYM", "Café ΩαβΔ План ±°∅²³½¼¾⅛"],
                ],
            }],
            "title": {"project": "東京", "drawing": "平面図 / مخطط", "number": "M101", "scale": "AUTO"},
        }],
    }
    inj_spec_path = os.path.join(TMP, "inj_sheet.json")
    with open(inj_spec_path, "w", encoding="utf-8") as f:
        json.dump(inj_spec, f, ensure_ascii=False)
    inj_pdf = os.path.join(TMP, "sheet_injected.pdf")
    run(["sheet", proj_inj, inj_spec_path, "--format", "pdf", "--out", inj_pdf])
    check_header_and_xref(inj_pdf)
    inj_sheet_size = os.path.getsize(inj_pdf)
    if inj_sheet_size > 1_000_000:
        fail(f"sheet_injected.pdf unexpectedly bloated ({inj_sheet_size} bytes) — subsetting failed?")
    r_inj = PdfReader(inj_pdf)
    inj_sheet_text = r_inj.pages[0].extract_text() or ""
    for tok in ["平面図", "東京", "مخطط", "الطابق", "ΩαβΔ", "План", "±°∅", "²³", "½¼¾⅛"]:
        if tok not in inj_sheet_text:
            fail(f"sheet_injected.pdf missing {tok!r}; got:\n{inj_sheet_text!r}")
    print(f"  sheet injected CJK+Arabic+built-in OK ({inj_sheet_size} bytes)")


def parse_clip_rects_pt(content_bytes):
    """Extract all `x y w h re W n` clip rectangles from a PDF content stream."""
    s = content_bytes.decode("latin1", errors="ignore")
    pat = re.compile(
        r"([-+]?\d+(?:\.\d+)?)\s+([-+]?\d+(?:\.\d+)?)\s+"
        r"([-+]?\d+(?:\.\d+)?)\s+([-+]?\d+(?:\.\d+)?)\s+re\s+W\s+n"
    )
    return [tuple(float(v) for v in m.groups()) for m in pat.finditer(s)]


def check_multipage_bookmarks_links_and_detail_clip():
    proj = os.path.join(TMP, "booklet_proj")
    ops = [
        create("S0", "Site", {"name": "Link Test", "display_units": "mm"}),
        create("L0", "Level", {"elevation": 0.0, "name": "Ground Floor"}),
        create("MC", "Material", {"name": "concrete"}),
        create("WT", "WallType", {"layer_thickness": [0.25], "layer_material": [ref("MC")], "layer_role": ["core"]}),
        create("W_S", "Wall", {"level": ref("L0"), "x1": 0.0, "y1": 0.0, "x2": 8.0, "y2": 0.0, "height": 3.0, "type": ref("WT")}),
        create("W_E", "Wall", {"level": ref("L0"), "x1": 8.0, "y1": 0.0, "x2": 8.0, "y2": 6.0, "height": 3.0, "type": ref("WT")}),
        create("W_N", "Wall", {"level": ref("L0"), "x1": 8.0, "y1": 6.0, "x2": 0.0, "y2": 6.0, "height": 3.0, "type": ref("WT")}),
        create("W_W", "Wall", {"level": ref("L0"), "x1": 0.0, "y1": 6.0, "x2": 0.0, "y2": 0.0, "height": 3.0, "type": ref("WT")}),
        create("D1", "Opening", {"host": ref("W_S"), "kind": "door", "offset": 1.2, "sill": 0.0, "width": 0.9, "height": 2.1}),
        create("SP1", "Space", {"level": ref("L0"), "x": 4.0, "y": 3.0, "name": "Main Hall"}),
        create("SEC_A", "SectionMarker", {
            "label": "A", "x1": -1.5, "y1": 3.0, "x2": 9.5, "y2": 3.0,
            "direction": "left", "sheet_ref": "A201", "view": "plan:L0@1.2",
        }),
        create("DET_1", "DetailMarker", {
            "label": "D1", "x": 0.0, "y": -0.5, "w": 3.0, "h": 2.5,
            "sheet_ref": "A301", "view": "plan:L0@1.2",
        }),
    ]
    apply_ops(proj, ops)

    # Single clipped detail export check: crop 3.0m x 2.5m at scale 1:20 (50 mm/m) => 150 mm x 125 mm
    det_pdf = os.path.join(TMP, "detail_export.pdf")
    run(["export", proj, "--format", "pdf", "--view", "detail:plan:L0@1.2@0,-0.5,3,2.5;scale=20", "--out", det_pdf])
    check_header_and_xref(det_pdf)
    det_reader = PdfReader(det_pdf)
    det_clips = parse_clip_rects_pt(det_reader.pages[0].get_contents().get_data())
    if not det_clips:
        fail("detail_export.pdf missing `re W n` vector clip path")
    rx, ry, rw, rh = det_clips[0]
    exp_x, exp_y, exp_w, exp_h = 10.0 * PT, 10.0 * PT, 150.0 * PT, 125.0 * PT
    if any(abs(a - b) > 0.25 for a, b in zip((rx, ry, rw, rh), (exp_x, exp_y, exp_w, exp_h))):
        fail(f"detail_export.pdf clip rect {(rx, ry, rw, rh)} != expected {(exp_x, exp_y, exp_w, exp_h)}")
    print(f"  detail export clip OK: {det_clips[0]}")

    # 3-sheet booklet with SectionMarker -> A201, DetailMarker -> A301, and clipped detail viewport on A301
    set_spec = {
        "sheets": [
            {
                "size": "A3",
                "viewports": [{"view": "plan:L0@1.2", "scale": 100, "x": 15, "y": 80, "w": 220, "h": 190, "title": "Ground Floor Plan"}],
                "title": {"project": "Booklet", "drawing": "Ground Plan", "number": "A101", "scale": "AUTO"},
            },
            {
                "size": "A3",
                "viewports": [{"view": "section:-1,3,9,3,auto_dims=on", "scale": "auto", "x": 15, "y": 80, "w": 360, "h": 180, "title": "Section A-A"}],
                "title": {"project": "Booklet", "drawing": "Section A-A", "number": "A201", "scale": "AUTO"},
            },
            {
                "size": "A3",
                "viewports": [{"view": "detail:plan:L0@1.2@0,-0.5,3,2.5", "scale": 20, "x": 20, "y": 70, "w": 200, "h": 180, "title": "Door Detail D1"}],
                "title": {"project": "Booklet", "drawing": "Door Detail", "number": "A301", "scale": "AUTO"},
            },
        ]
    }
    set_spec_path = os.path.join(TMP, "booklet.json")
    with open(set_spec_path, "w", encoding="utf-8") as f:
        json.dump(set_spec, f, ensure_ascii=False)
    set_pdf = os.path.join(TMP, "booklet.pdf")
    run(["sheet", proj, set_spec_path, "--format", "pdf", "--out", set_pdf])
    check_header_and_xref(set_pdf)

    reader = PdfReader(set_pdf)
    if len(reader.pages) != 3:
        fail(f"booklet.pdf has {len(reader.pages)} pages, expected 3")

    # Verify outline bookmarks match every sheet id and title -> exact page
    outlines = flatten_outline(reader)
    expected_bm = [("A101 Ground Plan", 0), ("A201 Section A-A", 1), ("A301 Door Detail", 2)]
    if outlines != expected_bm:
        fail(f"booklet.pdf outlines {outlines} != expected {expected_bm}")

    # Verify internal clickable /Link annotations on A101 resolve to A201 (page 1) and A301 (page 2)
    annots = reader.pages[0].get("/Annots") or []
    link_targets = {}
    mb = reader.pages[0].mediabox
    for a_ref in annots:
        a = a_ref.get_object()
        if a.get("/Subtype") != "/Link":
            continue
        rect = [float(v) for v in a.get("/Rect")]
        if not (0 <= rect[0] < rect[2] <= float(mb.width) and 0 <= rect[1] < rect[3] <= float(mb.height)):
            fail(f"invalid /Link rect {rect} outside MediaBox {mb}")
        dest = a.get("/Dest")
        if not dest:
            fail(f"/Link annotation missing /Dest: {a}")
        target_page_obj = dest[0].get_object()
        target_idx = next((i for i, pg in enumerate(reader.pages) if pg.get_object() == target_page_obj), None)
        if target_idx is None:
            fail(f"/Link /Dest does not resolve to any page in PDF: {dest}")
        link_targets[target_idx] = link_targets.get(target_idx, 0) + 1
    if link_targets.get(1, 0) < 1:
        fail(f"booklet.pdf A101 missing /Link to A201 (page 1); got {link_targets}")
    if link_targets.get(2, 0) < 1:
        fail(f"booklet.pdf A101 missing /Link to A301 (page 2); got {link_targets}")

    # Verify vector clip on A301 detail viewport matches crop bounds (3.0m x 2.5m at 1:20 = 150x125 mm)
    a301_clips = parse_clip_rects_pt(reader.pages[2].get_contents().get_data())
    if not a301_clips:
        fail("booklet.pdf A301 missing `re W n` clip path")
    # Viewport x=20, y=70, w=200, h=180, bar_h=9 -> avail_h=171; centered 150x125 mm crop:
    exp_cx = (20.0 + (200.0 - 150.0) / 2.0) * PT
    exp_cy = (70.0 + 9.0 + (171.0 - 125.0) / 2.0) * PT
    exp_cw = 150.0 * PT
    exp_ch = 125.0 * PT
    if not any(all(abs(a - b) <= 0.3 for a, b in zip(c, (exp_cx, exp_cy, exp_cw, exp_ch))) for c in a301_clips):
        fail(f"booklet.pdf A301 clips {a301_clips} missing exact detail crop {(exp_cx, exp_cy, exp_cw, exp_ch)}")

    print(f"  multipage bookmarks+links+detail clip OK: outlines={outlines}, links={link_targets}, a301_clip={a301_clips[0]}")


def check_oakridge_booklet():
    oak_dir = os.path.join(ROOT, "examples", "oakridge-house")
    a101 = json.load(open(os.path.join(oak_dir, "sheets", "A101.json"), encoding="utf-8"))
    a201 = json.load(open(os.path.join(oak_dir, "sheets", "A201.json"), encoding="utf-8"))
    set_path = os.path.join(TMP, "oakridge_set.json")
    with open(set_path, "w", encoding="utf-8") as f:
        json.dump({"sheets": [a101, a201]}, f, ensure_ascii=False)
    out_pdf = os.path.join(TMP, "oakridge.pdf")
    run(["sheet", oak_dir, set_path, "--format", "pdf", "--out", out_pdf])
    check_header_and_xref(out_pdf)

    reader = PdfReader(out_pdf)
    if len(reader.pages) < 2:
        fail(f"oakridge.pdf has {len(reader.pages)} pages, expected >= 2")
    outlines = flatten_outline(reader)
    a101_bm = [p for t, p in outlines if t.startswith("A101 ")]
    a201_bm = [p for t, p in outlines if t.startswith("A201 ")]
    if not a101_bm or not a201_bm:
        fail(f"oakridge.pdf missing A101/A201 bookmarks: {outlines}")
    a101_idx, a201_idx = a101_bm[0], a201_bm[0]

    # Check SEC_AA clickable /Link on A101 jumps directly to A201 page
    annots = reader.pages[a101_idx].get("/Annots") or []
    hits_a201 = 0
    for a_ref in annots:
        a = a_ref.get_object()
        if a.get("/Subtype") == "/Link" and a.get("/Dest"):
            target_obj = a["/Dest"][0].get_object()
            idx = next((i for i, pg in enumerate(reader.pages) if pg.get_object() == target_obj), None)
            if idx == a201_idx:
                hits_a201 += 1
    if hits_a201 < 1:
        fail(f"oakridge.pdf A101 (page {a101_idx}) missing clickable /Link to A201 (page {a201_idx})")

    all_text = "\n".join((pg.extract_text() or "") for pg in reader.pages)
    for tok in ["Oakridge House", "Ground & First Floor Plans", "A101", "A201", "m²"]:
        if tok not in all_text:
            fail(f"oakridge.pdf missing extracted Unicode text {tok!r}")
    print(f"  Oakridge booklet OK: {len(reader.pages)} pages, {os.path.getsize(out_pdf)} bytes, {hits_a201} SEC_AA links -> page {a201_idx}")


def main():
    check_assets()
    check_builtin_unicode_and_injected_fonts()
    check_multipage_bookmarks_links_and_detail_clip()
    check_oakridge_booklet()
    print("ALL T24.2 ORACLE CHECKS PASSED")


if __name__ == "__main__":
    main()
