"""External-oracle checker for T14.3: Oakridge House golden gate.

Usage:
  check.py <tmp_dir>
"""
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import v2


def check_validations(tmp_dir):
    for std in ("ibc", "eurocode", "uk-regs", "accessibility"):
        path = os.path.join(tmp_dir, f"val-{std}.json")
        with open(path) as f:
            data = json.load(f)
        violations = data.get("violations", data if isinstance(data, list) else [])
        if violations:
            v2.fail(f"Oakridge House has {len(violations)} violation(s) under {std}: {violations[:2]}")


def check_clashes(tmp_dir):
    with open(os.path.join(tmp_dir, "clash.json")) as f:
        data = json.load(f)
    clashes = data.get("clashes", data if isinstance(data, list) else [])
    hard = [c for c in clashes if c.get("severity", "hard") == "hard"]
    if hard:
        v2.fail(f"Oakridge House has {len(hard)} hard clash(es): {hard[:3]}")


def check_ifc(tmp_dir):
    import ifcopenshell
    import ifcopenshell.validate

    ifc_path = os.path.join(tmp_dir, "oakridge.ifc")
    model = ifcopenshell.open(ifc_path)
    if model.schema != "IFC4":
        v2.fail(f"expected IFC4, got {model.schema!r}")
    logger = ifcopenshell.validate.json_logger()
    ifcopenshell.validate.validate(model, logger)
    errors = [s for s in logger.statements if s.get("level") == "error"]
    if errors:
        v2.fail(f"Oakridge IFC4 schema validation errors: {errors[:3]}")

    with open(os.path.join(tmp_dir, "src.arch.json")) as f:
        src_rooms = sorted(r.get("area", 0.0) for r in json.load(f).get("rooms", []))
    with open(os.path.join(tmp_dir, "rt.arch.json")) as f:
        rt_rooms = sorted(r.get("area", 0.0) for r in json.load(f).get("rooms", []))
    if len(src_rooms) != len(rt_rooms):
        v2.fail(f"Oakridge round-trip room count mismatch: src={len(src_rooms)} rt={len(rt_rooms)}")
    for a, b in zip(src_rooms, rt_rooms):
        if abs(a - b) > 1e-3:
            v2.fail(f"Oakridge round-trip room area drift: src={a} rt={b}")


def check_sheets(tmp_dir):
    import ezdxf
    from pypdf import PdfReader

    for sheet in ("A101", "A201"):
        dxf_path = os.path.join(tmp_dir, f"{sheet}.dxf")
        pdf_path = os.path.join(tmp_dir, f"{sheet}.pdf")
        if os.path.exists(dxf_path):
            doc = ezdxf.readfile(dxf_path)
            auditor = doc.audit()
            if auditor.errors:
                v2.fail(f"{sheet}.dxf has {len(auditor.errors)} audit error(s)")
        if os.path.exists(pdf_path):
            reader = PdfReader(pdf_path)
            if len(reader.pages) < 1:
                v2.fail(f"{sheet}.pdf has no pages")
            text = "\n".join(p.extract_text() or "" for p in reader.pages)
            if "m²" not in text and "m2" not in text:
                v2.fail(f"{sheet}.pdf missing area unit label (m²)")


def check_render(tmp_dir):
    from PIL import Image
    import numpy as np

    png_path = os.path.join(tmp_dir, "hero.png")
    img = Image.open(png_path).convert("RGB")
    arr = np.asarray(img, dtype=np.float32)
    if arr.shape[0] < 100 or arr.shape[1] < 100:
        v2.fail(f"hero.png too small: {arr.shape}")
    std = float(arr.std())
    if std < 5.0:
        v2.fail(f"hero.png looks flat/blank (pixel std={std:.2f})")


def main():
    if len(sys.argv) != 2:
        v2.fail("usage: check.py <tmp_dir>")
    tmp_dir = sys.argv[1]
    check_validations(tmp_dir)
    check_clashes(tmp_dir)
    check_ifc(tmp_dir)
    check_sheets(tmp_dir)
    check_render(tmp_dir)
    print("T14.3 golden gate check OK")


if __name__ == "__main__":
    main()
