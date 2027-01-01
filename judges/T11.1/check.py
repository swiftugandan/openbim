"""T11.1 oracle: ViewSpec bounded depths, hidden=on|off, discipline filters & per-layer wall hatches. Usage: python -I check.py <bim>"""
import atexit
import os
import shutil
import sys
import tempfile
import xml.etree.ElementTree as ET

import ezdxf

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import Bim, create, ref, ops_doc  # noqa: E402

BIM = sys.argv[1]
TMP = tempfile.mkdtemp(prefix="judge-t111-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def svg_entities(path):
    tree = ET.parse(path)
    root = tree.getroot()
    ids = set()
    layer_ids = {}
    for el in root.iter():
        tag = el.tag.split("}")[-1]
        if tag == "g" and el.get("id"):
            lid = el.get("id")
            if lid in ("CUT", "PROJECTION", "HIDDEN", "HATCH", "DIMENSION", "ANNOTATION", "GRID", "SYMBOL"):
                s = layer_ids.setdefault(lid, set())
                for ch in el.iter():
                    if ch.get("data-entity"):
                        s.add(ch.get("data-entity"))
        if el.get("data-entity"):
            ids.add(el.get("data-entity"))
    return ids, layer_ids


def main():
    b = Bim(BIM)
    d = b.project("p111")

    ops = [
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("M_BRICK", "Material", {"name": "brick", "base_color": "#b85038", "hatch_pattern": "brick"}),
        create("M_INSUL", "Material", {"name": "insulation", "base_color": "#f0e080", "hatch_pattern": "insulation"}),
        create("M_CONC", "Material", {"name": "concrete", "base_color": "#9a9a9a", "hatch_pattern": "concrete"}),
        create("M_STEEL", "Material", {"name": "steel", "base_color": "#607080", "metallic": 0.8}),
        create("WT_MULTI", "WallType", {
            "layer_thickness": [0.10, 0.12, 0.15],
            "layer_material": [ref("M_BRICK"), ref("M_INSUL"), ref("M_CONC")],
        }),
        create("WT_INT", "WallType", {"layer_thickness": [0.12], "layer_material": [ref("M_CONC")]}),
        # Ground floor shell (L0)
        create("W0_S", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 8, "y2": 0, "height": 3.0, "type": ref("WT_MULTI")}),
        create("W0_E", "Wall", {"level": ref("L0"), "x1": 8, "y1": 0, "x2": 8, "y2": 6, "height": 3.0, "type": ref("WT_MULTI")}),
        create("W0_N", "Wall", {"level": ref("L0"), "x1": 8, "y1": 6, "x2": 0, "y2": 6, "height": 3.0, "type": ref("WT_MULTI")}),
        create("W0_W", "Wall", {"level": ref("L0"), "x1": 0, "y1": 6, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT_MULTI")}),
        # Downstairs-only interior wall behind W0_S
        create("W0_INT", "Wall", {"level": ref("L0"), "x1": 2, "y1": 3, "x2": 6, "y2": 3, "height": 2.5, "type": ref("WT_INT")}),
        # Structural column (struct discipline)
        create("COL0", "Column", {"x": 4, "y": 1.5, "base": ref("L0"), "top": ref("L1"), "section_b": 0.4, "section_h": 0.4, "material": ref("M_STEEL")}),
        # Upper floor shell (L1)
        create("W1_S", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 8, "y2": 0, "height": 3.0, "type": ref("WT_MULTI")}),
        create("W1_E", "Wall", {"level": ref("L1"), "x1": 8, "y1": 0, "x2": 8, "y2": 6, "height": 3.0, "type": ref("WT_MULTI")}),
        create("W1_N", "Wall", {"level": ref("L1"), "x1": 8, "y1": 6, "x2": 0, "y2": 6, "height": 3.0, "type": ref("WT_MULTI")}),
        create("W1_W", "Wall", {"level": ref("L1"), "x1": 0, "y1": 6, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT_MULTI")}),
    ]
    b.apply(d, ops_doc(*ops, schema=2))

    # 1. Upper-floor plan: ZERO downstairs-only wall bleed-through
    p_l1 = os.path.join(TMP, "plan_l1.svg")
    b.run(["export", d, "--format", "svg", "--view", "plan:L1@1.2", "--out", p_l1])
    ents_l1, layers_l1 = svg_entities(p_l1)
    if "W0_INT" in ents_l1:
        fail("plan:L1@1.2 bled downstairs-only wall W0_INT into upper-floor plan")
    if "COL0" in ents_l1:
        fail("plan:L1@1.2 bled downstairs-only column COL0 into upper-floor plan")
    if "W1_S" not in ents_l1:
        fail("plan:L1@1.2 missing upper-floor wall W1_S")

    # 2. Arch elevation default (hidden=off): zero interior X-ray lines; hidden=on includes W0_INT
    e_off = os.path.join(TMP, "elev_off.svg")
    e_on = os.path.join(TMP, "elev_on.svg")
    b.run(["export", d, "--format", "svg", "--view", "elevation:s", "--out", e_off])
    b.run(["export", d, "--format", "svg", "--view", "elevation:s", "--hidden", "on", "--out", e_on])
    _, lay_off = svg_entities(e_off)
    _, lay_on = svg_entities(e_on)
    if "W0_INT" in lay_off.get("HIDDEN", set()):
        fail("elevation:s (default hidden=off) emitted X-ray HIDDEN lines for interior wall W0_INT")
    if not lay_on.get("HIDDEN"):
        fail("elevation:s --hidden on emitted no HIDDEN layer entities")

    # 3. Depth clipping: section with depth=1.5 should exclude W0_INT (at y=3)
    s_short = os.path.join(TMP, "sec_short.svg")
    b.run(["export", d, "--format", "svg", "--view", "section:-1,-0.5,9,-0.5", "--depth", "1.5", "--out", s_short])
    ents_s, _ = svg_entities(s_short)
    if "W0_INT" in ents_s:
        fail("section --depth 1.5 failed to clip W0_INT at y=3.0")

    # 4. Discipline filter: --discipline arch excludes structural Column COL0 on L0 plan
    p_l0_arch = os.path.join(TMP, "plan_l0_arch.svg")
    b.run(["export", d, "--format", "svg", "--view", "plan:L0@1.2", "--discipline", "arch", "--out", p_l0_arch])
    ents_arch, _ = svg_entities(p_l0_arch)
    if "COL0" in ents_arch:
        fail("--discipline arch failed to filter out structural column COL0")

    # 5. Multi-layer wall hatches in DXF: 3-layer wall W0_S must produce >= 3 HATCH entities
    p_dxf = os.path.join(TMP, "plan_l0.dxf")
    b.run(["export", d, "--format", "dxf", "--view", "plan:L0@1.2", "--out", p_dxf])
    doc = ezdxf.readfile(p_dxf)
    hatches = [e for e in doc.modelspace() if e.dxftype() == "HATCH"]
    if len(hatches) < 3:
        fail(f"expected >= 3 per-layer HATCH entities for 3-layer wall, got {len(hatches)}")
    patterns = {h.dxf.get("pattern_name", "").lower() for h in hatches}
    if len(patterns) < 2:
        fail(f"expected distinct hatch patterns across brick/insulation/concrete layers, got {patterns}")

    print("T11.1 judge: all checks passed")


if __name__ == "__main__":
    main()
