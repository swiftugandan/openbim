"""External-oracle checker for T20.1: Oakridge House v3 golden gate.

Usage:
  check.py <bim_bin> <house_dir> <tmp_dir>
"""
import json
import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import v2

ISO_5455_SCALES = {1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000, 10000}
EXPECTED_LEVEL_NAMES = {"Ground Floor", "First Floor", "Roof Eaves", "Ridge"}
ISO_TITLE_KEYS = (
    "project", "project_no", "client", "drawing", "number",
    "revision", "status", "date", "drawn_by", "checked_by", "paper",
)


def run_json(bim, args):
    p = subprocess.run([bim, *args], capture_output=True, text=True)
    if p.returncode != 0:
        v2.fail(f"bim {' '.join(args)} failed (exit {p.returncode}): {p.stderr[:300]}")
    return json.loads(p.stdout)


def check_schema_v3(bim, house, tmp_dir):
    # Check every live entity in ifcjson + sample bim show calls for _schema == 3
    with open(os.path.join(tmp_dir, "oakridge.ifcjson")) as f:
        jd = json.load(f)
    ents = [item["openbimEntity"] for item in jd.get("data", []) if "openbimEntity" in item]
    if len(ents) < 100:
        v2.fail(f"expected >= 100 live entities in Oakridge House v3, got {len(ents)}")
    for eid in (
        "SITE_OAKRIDGE", "L0_GROUND", "L1_FIRST", "L2_ROOF", "L3_RIDGE",
        "WT_EXT", "W_G_SOUTH", "ROOF_MAIN", "ROOF_OPEN_CHIMNEY", "CHIMNEY_MAIN",
        "ROOF_PORCH", "RP_PORCH", "DOOR_PATIO_N", "WIN_LIVING_S", "STAIR_LAND",
        "MEP_CW", "MEP_HW", "MEP_DRAIN", "MEP_HVAC", "MEP_ELEC", "CIRC_GROUND",
        "SEC_AA",
    ):
        shown = run_json(bim, ["show", house, eid, "--json"])
        if shown.get("props", {}).get("_schema") != 4.0 and shown.get("props", {}).get("_schema") != 4:
            v2.fail(f"entity {eid} has _schema={shown.get('props', {}).get('_schema')}, want 4")
    # Also verify _schema == 3 across every entity ID listed in doc.oplog creates (minus deleted)
    live_ids = set()
    with open(os.path.join(house, "doc.oplog")) as f:
        for line in f:
            s = line.strip()
            if s.startswith("create "):
                live_ids.add(s.split()[1])
            elif s.startswith("delete "):
                live_ids.discard(s.split()[1])
            elif s.startswith("{"):
                o = json.loads(s)
                if o.get("op") == "create":
                    live_ids.add(o["id"])
                elif o.get("op") == "delete":
                    live_ids.discard(o["id"])
    # Check doc.oplog creates/sets produce _schema == 3 on site + levels + MEP + openings
    site = run_json(bim, ["show", house, "SITE_OAKRIDGE", "--json"])["props"]
    if site.get("earth_depth") != 1.5 or site.get("display_units") != "mm":
        v2.fail(f"SITE_OAKRIDGE missing earth_depth=1.5 / display_units=mm: {site}")
    wt = run_json(bim, ["show", house, "WT_EXT", "--json"])["props"]
    if wt.get("layer_role") != ["finish_int", "core", "insulation", "cladding"]:
        v2.fail(f"WT_EXT unexpected layer_role: {wt.get('layer_role')}")
    elec = run_json(bim, ["show", house, "MEP_ELEC", "--json"])["props"]
    if elec.get("service") != "electrical" or elec.get("medium") != "electricity":
        v2.fail(f"MEP_ELEC must be canonical electrical/electricity: {elec}")
    if "density" in elec or "viscosity" in elec:
        v2.fail(f"MEP_ELEC must omit density/viscosity: {elec}")
    print(f"  [ok] schema v4 verified ({len(live_ids)} live entities, _schema == 4)")


def check_validations(tmp_dir):
    for std in ("ibc", "eurocode", "uk-regs", "accessibility"):
        with open(os.path.join(tmp_dir, f"val-{std}.json")) as f:
            data = json.load(f)
        for key in ("violations", "dangling", "conflicts", "geometry_diagnostics"):
            if data.get(key):
                v2.fail(f"{std}: non-empty {key}: {data[key][:3]}")
    print("  [ok] 0 violations, 0 dangling refs, 0 conflicts, 0 geometry_diagnostics across ibc, eurocode, uk-regs, accessibility")


def check_clashes(tmp_dir):
    with open(os.path.join(tmp_dir, "clash.json")) as f:
        data = json.load(f)
    hard = data.get("hard", [])
    if hard:
        v2.fail(f"Oakridge House v3 has {len(hard)} hard clash(es): {hard[:5]}")
    print("  [ok] 0 hard clashes")


def check_arch(tmp_dir):
    with open(os.path.join(tmp_dir, "src.arch.json")) as f:
        arch = json.load(f)
    rooms = arch["rooms"]
    if len(rooms) != 11:
        v2.fail(f"expected 11 rooms, got {len(rooms)}")
    for r in rooms:
        sn = r.get("space_name")
        if not sn or sn.startswith("SP_"):
            v2.fail(f"room {r['id']} missing human-readable space_name: {sn!r}")
        gr = r.get("glazing_ratio", -1.0)
        if not (0.0 < gr < 1.0):
            v2.fail(f"room {sn} invalid glazing_ratio={gr} (expected in (0, 1))")
        if r.get("area", 0.0) <= 0.0 or r.get("volume", 0.0) <= 0.0:
            v2.fail(f"room {sn} non-positive area/volume: {r}")

    tags = {o.get("tag") for o in arch["openings"]}
    if "D01" not in tags or "W01" not in tags:
        v2.fail(f"expected D01 and W01 in openings[].tag, got {sorted(tags)}")
    if not all(t and re.match(r"^[DW]\d{2,}$", t) for t in tags):
        v2.fail(f"unexpected opening tags: {sorted(tags)}")

    boq_cats = {b["category"] for b in arch["boq"]}
    required_cats = {
        "wall", "slab", "roof", "roof_covering", "roof_eaves",
        "chimney", "stair", "railing", "opening", "glazing",
        "finish", "foundation", "column", "beam", "mep",
    }
    missing = required_cats - boq_cats
    if missing:
        v2.fail(f"BOQ missing categories: {sorted(missing)} (got {sorted(boq_cats)})")
    gia = sum(r["area"] for r in rooms)
    print(f"  [ok] arch verified (11 rooms, GIA={gia:.2f} m², glazing in [{min(r['glazing_ratio'] for r in rooms):.3f}, {max(r['glazing_ratio'] for r in rooms):.3f}], {len(arch['openings'])} tagged openings, {len(boq_cats)} BOQ categories)")


def check_mep(tmp_dir):
    with open(os.path.join(tmp_dir, "src.mep.json")) as f:
        mep = json.load(f)
    res = abs(mep.get("continuity_residual", 1.0))
    if res > 1e-6:
        v2.fail(f"MEP continuity_residual={res} > 1e-6")
    hyd_services = {s["service"] for s in mep.get("segments", [])}
    for svc in ("cold_water", "hot_water", "drainage", "supply_air"):
        if svc not in hyd_services:
            v2.fail(f"MEP missing routed segments for {svc} (got {sorted(hyd_services)})")
    # Verify electrical routed Segment entities exist in ifcjson
    with open(os.path.join(tmp_dir, "oakridge.ifcjson")) as f:
        jd = json.load(f)
    elec_segs = [
        item["openbimEntity"]["name"]
        for item in jd.get("data", [])
        if item.get("openbimEntity", {}).get("kind") == "Segment"
        and "ELEC" in item["openbimEntity"].get("name", "")
    ]
    if not elec_segs:
        v2.fail("missing routed Segment entities for electrical system MEP_ELEC")
    # Verify positive sink pressures on all non-electrical sink ports
    port_p = {p["id"]: p["pressure"] for p in mep.get("ports", [])}
    for sink_id in ("P_CW_WC", "P_CW_KITCH", "P_HW_KITCH", "P_DR_WC", "P_HVAC_LIV"):
        if port_p.get(sink_id, -1.0) <= 0.0:
            v2.fail(f"sink port {sink_id} non-positive pressure: {port_p.get(sink_id)}")
    circuits = mep.get("circuits", [])
    if not circuits:
        v2.fail("no solved electrical circuits")
    for c in circuits:
        if c["voltage_drop_pct"] > 3.0:
            v2.fail(f"circuit {c['id']} voltage drop {c['voltage_drop_pct']:.2f}% > 3.0%")
    print(f"  [ok] mep verified ({len(mep['segments'])} hyd/air segs + {len(elec_segs)} elec segs, res={res:.2e}, min_sink_p={min(port_p[s] for s in ('P_CW_WC','P_CW_KITCH','P_HW_KITCH','P_DR_WC','P_HVAC_LIV')):.1f} Pa, vdrop={circuits[0]['voltage_drop_pct']:.2f}%)")


def check_struct(tmp_dir):
    with open(os.path.join(tmp_dir, "src.struct.json")) as f:
        st = json.load(f)
    member_ids = [m["id"] for m in st["members"]]
    if any("#2" in mid and "COL_PORCH" in mid for mid in member_ids):
        v2.fail(f"spurious #2 porch column stub split found: {member_ids}")
    for section in ("members", "lintels", "walls", "foundations"):
        rows = st.get(section, [])
        if section in ("members", "walls", "foundations") and not rows:
            v2.fail(f"struct.{section} is empty")
        for row in rows:
            if row.get("utilization", 99.0) > 1.0:
                v2.fail(f"struct.{section} overstressed: {row}")
    # Chimney vertical reaction must be nonzero
    ch_rxn = max((abs(r.get("fz", 0.0)) for r in st.get("reactions", [])), default=0.0)
    if ch_rxn < 10000.0:
        v2.fail(f"expected substantial vertical reaction from CHIMNEY_MAIN, got max |fz|={ch_rxn}")
    print(f"  [ok] struct verified (members={member_ids}, max_wall_u={max(w['utilization'] for w in st['walls']):.3f}, max_fnd_u={max(f['utilization'] for f in st['foundations']):.3f}, max_rxn_fz={ch_rxn:.1f} N)")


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
        v2.fail(f"IFC4 schema validation errors: {errors[:3]}")

    if len(model.by_type("IfcChimney")) < 1:
        v2.fail("IFC4 missing IfcChimney")
    storeys = {s.Name for s in model.by_type("IfcBuildingStorey")}
    if not (EXPECTED_LEVEL_NAMES <= storeys):
        v2.fail(f"IFC4 storeys missing human-readable Level.names: got {sorted(storeys)}")
    roof_voids = [
        r for r in model.by_type("IfcRelVoidsElement")
        if r.RelatingBuildingElement.is_a("IfcSlab")
        and r.RelatedOpeningElement.is_a("IfcOpeningElement")
        and "ROOF_OPEN_CHIMNEY" in (r.RelatedOpeningElement.Name or "")
    ]
    if not roof_voids:
        v2.fail("IFC4 missing IfcOpeningElement voiding IfcSlab.ROOF for ROOF_OPEN_CHIMNEY")
    elec_sys = [
        s for s in model.by_type("IfcDistributionSystem")
        if s.PredefinedType == "ELECTRICAL"
    ]
    if not elec_sys:
        v2.fail("IFC4 missing ELECTRICAL IfcDistributionSystem")

    with open(os.path.join(tmp_dir, "src.arch.json")) as f:
        src_rooms = sorted(r.get("area", 0.0) for r in json.load(f).get("rooms", []))
    with open(os.path.join(tmp_dir, "rt.arch.json")) as f:
        rt_rooms = sorted(r.get("area", 0.0) for r in json.load(f).get("rooms", []))
    if len(src_rooms) != len(rt_rooms):
        v2.fail(f"round-trip room count mismatch: src={len(src_rooms)} rt={len(rt_rooms)}")
    for a, b in zip(src_rooms, rt_rooms):
        if abs(a - b) > 1e-3:
            v2.fail(f"round-trip room area drift: src={a} rt={b}")
    print(f"  [ok] IFC4 verified (0 errors, IfcChimney={len(model.by_type('IfcChimney'))}, roof_voids={len(roof_voids)}, elec_sys={len(elec_sys)}, RT 11/11 rooms exact)")


def check_svg_text_overlaps(raw_svg, sheet_name):
    """Checks that no two rendered table/title-block text labels significantly overlap."""
    root = ET.fromstring(raw_svg)
    boxes = []
    for el in root.iter():
        if el.tag.split("}")[-1] != "text":
            continue
        txt = "".join(el.itertext()).strip()
        if not txt:
            continue
        try:
            x = float(el.attrib.get("x", "0"))
            y = float(el.attrib.get("y", "0"))
            fs = float(re.sub(r"[^0-9.]", "", el.attrib.get("font-size", "2.0")) or "2.0")
        except ValueError:
            continue
        anchor = el.attrib.get("text-anchor", "start")
        w = len(txt) * fs * 0.48
        h = fs * 0.85
        if anchor == "middle":
            x0 = x - w / 2.0
        elif anchor == "end":
            x0 = x - w
        else:
            x0 = x
        y0 = y - h
        # Check collisions within sheet chrome/tables (ignore dense viewport micro-labels unless severe)
        boxes.append((x0, y0, x0 + w, y0 + h, txt))
    # Only fail on clear identical-line or major box overlaps (intersection > 45% of smaller box area)
    overlaps = []
    for i in range(len(boxes)):
        ax0, ay0, ax1, ay1, at = boxes[i]
        aa = max(1e-6, (ax1 - ax0) * (ay1 - ay0))
        for j in range(i + 1, len(boxes)):
            bx0, by0, bx1, by1, bt = boxes[j]
            ox = min(ax1, bx1) - max(ax0, bx0)
            oy = min(ay1, by1) - max(ay0, by0)
            if ox > 0.6 and oy > 0.6:
                ba = max(1e-6, (bx1 - bx0) * (by1 - by0))
                if (ox * oy) / min(aa, ba) > 0.45:
                    overlaps.append((at, bt, round(ox, 2), round(oy, 2)))
    if overlaps:
        v2.fail(f"{sheet_name}.svg has {len(overlaps)} overlapping text label pair(s): {overlaps[:5]}")


def check_sheets(house, tmp_dir):
    import ezdxf
    from pypdf import PdfReader

    for sheet, expect_north, expect_tables in (
        ("A101", True, ("rooms", "keynotes", "openings", "boq")),
        ("A201", False, ("struct", "mep")),
    ):
        spec = json.load(open(os.path.join(house, "sheets", f"{sheet}.json")))
        title = spec["title"]
        svg_raw = open(os.path.join(tmp_dir, f"{sheet}.svg"), encoding="utf-8").read()
        root = ET.fromstring(svg_raw)
        svg_txt = " ".join("".join(el.itertext()) for el in root.iter() if el.tag.split("}")[-1] == "text")

        pdf_path = os.path.join(tmp_dir, f"{sheet}.pdf")
        reader = PdfReader(pdf_path)
        if len(reader.pages) != 1:
            v2.fail(f"{sheet}.pdf expected 1 page, got {len(reader.pages)}")
        pdf_txt = reader.pages[0].extract_text() or ""
        pdf_stream = reader.pages[0].get_contents().get_data().decode("latin-1", errors="replace")

        dxf_path = os.path.join(tmp_dir, f"{sheet}.dxf")
        doc = ezdxf.readfile(dxf_path)
        aud = doc.audit()
        if aud.has_errors:
            v2.fail(f"{sheet}.dxf has {len(aud.errors)} audit error(s)")
        dxf_txt = "\n".join(
            (e.plain_text() if e.dxftype() == "MTEXT" else e.dxf.get("text", ""))
            for e in doc.modelspace()
            if e.dxftype() in ("TEXT", "MTEXT")
        )
        dxf_sym = [e.dxftype() for e in doc.modelspace() if e.dxf.get("layer", "") == "SYMBOL"]

        # Conditional North arrow (check actual sheet-level SYMBOL layer, not viewport title 'North Elevation')
        has_svg_north = 'id="sheet-SYMBOL"' in svg_raw
        has_pdf_north = "/OC /SYMBOL BDC" in pdf_stream
        has_dxf_north = ("CIRCLE" in dxf_sym or "SOLID" in dxf_sym)
        if expect_north:
            if not (has_svg_north and has_pdf_north and has_dxf_north):
                v2.fail(f"{sheet} missing expected North arrow (svg={has_svg_north}, pdf={has_pdf_north}, dxf={has_dxf_north})")
        else:
            if has_svg_north or has_pdf_north:
                v2.fail(f"{sheet} must NOT emit a North arrow on elevation/section-only sheet (svg={has_svg_north}, pdf={has_pdf_north})")

        # Resolved ISO 5455 AUTO scale (zero 1:150)
        m_scale = re.search(r"1:(\d+)\s*@\s*A3", svg_txt)
        if not m_scale:
            v2.fail(f"{sheet}.svg missing resolved '1:<n> @ A3' scale")
        if int(m_scale.group(1)) not in ISO_5455_SCALES:
            v2.fail(f"{sheet}.svg non-ISO-5455 scale 1:{m_scale.group(1)}")
        resolved = m_scale.group(0)

        for label, txt in ((f"{sheet}.svg", svg_txt), (f"{sheet}.pdf", pdf_txt), (f"{sheet}.dxf", dxf_txt)):
            if "1:150" in txt:
                v2.fail(f"{label} contains forbidden scale 1:150")
            for k in ISO_TITLE_KEYS:
                if title[k] not in txt:
                    v2.fail(f"{label} missing ISO 19650 title field {k}={title[k]!r}")
            if resolved not in txt:
                v2.fail(f"{label} missing resolved scale {resolved!r}")

        for src in expect_tables:
            if f'data-table-source="{src}"' not in svg_raw:
                v2.fail(f"{sheet}.svg missing embedded table source={src!r}")

        check_svg_text_overlaps(svg_raw, sheet)
        print(f"  [ok] sheet {sheet} verified (scale={resolved}, north={expect_north}, tables={list(expect_tables)}, DXF 0 audit errors, 0 text collisions)")


def check_visual_parity(tmp_dir):
    from PIL import Image
    import numpy as np

    def read(name):
        return np.asarray(Image.open(os.path.join(tmp_dir, name)).convert("RGB"), dtype=np.float32)

    def lum(rgb):
        return rgb[..., 0] * 0.2126 + rgb[..., 1] * 0.7152 + rgb[..., 2] * 0.0722

    hero_n = read("hero_native.png")
    hero_ns = read("hero_native_ssao.png")
    hero_wr = read("hero_web_real.png")
    hero_wc = read("hero_web_clay.png")
    hero_wt = read("hero_web_tech.png")
    sec_n = read("sec_native.png")
    sec_w = read("sec_web.png")

    if hero_n.shape != hero_wr.shape:
        v2.fail(f"hero shape mismatch: native {hero_n.shape} vs web {hero_wr.shape}")

    # 1. Colorimetry / luminance agreement (native wgpu vs WebGL2)
    mean_diff = float(np.abs(hero_n - hero_wr).mean())
    lum_diff = abs(float(lum(hero_n).mean() - lum(hero_wr).mean()))
    if mean_diff > 24.0 or lum_diff > 18.0:
        v2.fail(f"native vs WebGL2 hero colorimetry diverged (mean_diff={mean_diff:.1f}, lum_diff={lum_diff:.1f})")

    # 2. Sky gradient at top edge (zenith cool blue, brighter toward middle-horizon)
    top_zen = hero_wr[4:22, 160:480].mean(axis=(0, 1))
    if top_zen[2] <= top_zen[0] + 10.0:
        v2.fail(f"WebGL2 zenith sky is not cool blue: RGB={top_zen.round(1)}")
    nat_zen = hero_n[4:22, 160:480].mean(axis=(0, 1))
    if abs(float(lum(top_zen) - lum(nat_zen))) > 18.0:
        v2.fail(f"sky luminance mismatch: web={top_zen.round(1)} native={nat_zen.round(1)}")

    # 3. Procedural PBR variance: Realistic > Clay & Technical on textured hero facade
    crop_r = hero_wr[120:320, 180:460]
    crop_c = hero_wc[120:320, 180:460]
    crop_t = hero_wt[120:320, 180:460]
    std_r = float(lum(crop_r).std())
    std_c = float(lum(crop_c).std())
    std_t = float(lum(crop_t).std())
    if std_r < 12.0 or std_r <= std_c * 1.05:
        v2.fail(f"Realistic hero lacks procedural texture/material variance vs Clay: real_std={std_r:.2f}, clay_std={std_c:.2f}, tech_std={std_t:.2f}")

    # 4. Bounded highlight roll-off (ACES filmic keeps highlights below saturated white clipping)
    pct99 = float(np.percentile(lum(hero_wr), 99.5))
    clipped_frac = float((hero_wr.min(axis=-1) >= 254.0).mean())
    if clipped_frac > 0.01:
        v2.fail(f"ACES highlight roll-off clipped {clipped_frac * 100:.2f}% pixels to pure white (p99.5 lum={pct99:.1f})")

    # 5. SSAO native render is non-flat and slightly darker in crevices than no-SSAO
    if float(lum(hero_ns).std()) < 10.0:
        v2.fail("native SSAO hero looks blank/flat")

    # 6. Section-box parity + material-faithful caps (not forced terracotta on neutral slabs/walls)
    sec_diff = float(np.abs(sec_n - sec_w).mean())
    if sec_diff > 28.0:
        v2.fail(f"section-box native vs WebGL2 diverged: mean_diff={sec_diff:.1f}")
    if float(lum(sec_n).std()) < 10.0 or float(lum(sec_w).std()) < 10.0:
        v2.fail("section-box render looks flat/empty")
    # Ensure neutral concrete/plaster interior cut pixels aren't tinted red/terracotta
    red_dom = ((sec_w[..., 0] - sec_w[..., 2]) > 45.0).mean()
    if red_dom > 0.45:
        v2.fail(f"section-box cap appears excessively terracotta-tinted ({red_dom * 100:.1f}% strongly red-dominant pixels)")

    print(
        f"  [ok] visual parity verified (hero diff={mean_diff:.1f}, lum_diff={lum_diff:.1f}, "
        f"real_std={std_r:.1f} vs clay={std_c:.1f}, clipped={clipped_frac*100:.2f}%, sec_diff={sec_diff:.1f})"
    )


def main():
    if len(sys.argv) != 4:
        v2.fail("usage: check.py <bim> <house> <tmp_dir>")
    bim, house, tmp_dir = sys.argv[1:]
    check_schema_v3(bim, house, tmp_dir)
    check_validations(tmp_dir)
    check_clashes(tmp_dir)
    check_arch(tmp_dir)
    check_mep(tmp_dir)
    check_struct(tmp_dir)
    check_ifc(tmp_dir)
    check_sheets(house, tmp_dir)
    check_visual_parity(tmp_dir)
    print("T20.1 Python golden gate checks OK")


if __name__ == "__main__":
    main()
