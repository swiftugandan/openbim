#!/usr/bin/env python3
"""End-to-end verification oracle for T30.1: Golden House & Campus Gate.

Verifies:
  1. Strict "schema": 4, typed bim-sdk authoring (zero raw op strings), zero manual
     SlabOpening/RoofOpening duplicates, and full v4 capability showcase in both
     examples/oakridge-house and examples/oakridge-campus.
  2. Zero GeometryDiagnostics on oakridge-house and oakridge-campus (--link-root examples).
  3. Zero violations across ibc, eurocode, uk-regs, accessibility for:
     - oakridge-house --option OPT_GARDEN_ROOM
     - oakridge-house --option OPT_CONSERVATORY
     - oakridge-campus --option OPT_PAV_VAULT --link-root examples
  4. Zero hard clashes on oakridge-house (--option OPT_GARDEN_ROOM) and
     oakridge-campus (--option OPT_PAV_VAULT --link-root examples).
  5. All 6 trade engines (arch, struct w/ punching_shear, mep w/ gravity drainage slopes,
     energy, carbon, cost_schedule).
  6. Native wgpu renders & sheet SVGs pass judges/visual_oracles.py.
  7. Unified two-pass ISO 129-1 bim sheet multi-page hyperlinked Unicode PDF booklet
     (A101, A201, A301 with enlarged DetailMarker view) passes pypdf checks.
  8. Lossless IFC4X3_ADD2 export + ifcopenshell.validate (0 errors) + round-trip import.
  9. GLB export + gltf-validator (0 errors).
 10. gbXML export + XML well-formedness & ID-ref checks.
 11. BCF 3.0 export + XSD validation (version/extensions/markup/visinfo) + PNG snapshot.
 12. Live wss:// TLS in-protocol Hello auth + branch push/pull + semantic merge --review.
"""
from __future__ import annotations

import datetime
import ipaddress
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import zipfile
import struct
import zlib
import xml.etree.ElementTree as ET
from pathlib import Path

import ifcopenshell
import ifcopenshell.validate
from pypdf import PdfReader
import xmlschema

BIM = sys.argv[1]
ROOT = Path(sys.argv[2])
ORACLES = Path(sys.argv[3])
TMP = Path(sys.argv[4])

HOUSE = ROOT / "examples" / "oakridge-house"
CAMPUS = ROOT / "examples" / "oakridge-campus"
EXAMPLES = ROOT / "examples"
PT = 72.0 / 25.4


def fail(msg: str) -> None:
    print(f"T30.1 FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def run_bim(args: list[str], *, expect: tuple[int, ...] = (0,), env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    merged = os.environ.copy()
    if env:
        merged.update(env)
    proc = subprocess.run([BIM, *args], capture_output=True, text=True, timeout=180, env=merged)
    if proc.returncode not in expect:
        fail(
            f"bim {' '.join(args)} exited {proc.returncode} (expected {expect})\n"
            f"stdout:\n{proc.stdout[:1500]}\nstderr:\n{proc.stderr[:1500]}"
        )
    return proc


def check_schema_and_sdk_authoring() -> None:
    print("[1/10] Checking schema 4, bim-sdk authoring, zero manual voids & capability showcase")
    forbidden_raw = [
        '"create ',
        "'create ",
        '"set ',
        "'set ",
        '"connect ',
        "'connect ",
        '"op": "create"',
        "'op': 'create'",
        '"op": "set"',
        "'op': 'set'",
    ]
    for proj in (HOUSE, CAMPUS):
        src = (proj / "build.py").read_text(encoding="utf-8")
        if "ProjectBuilder" not in src or "bim_sdk" not in src:
            fail(f"{proj.name}/build.py must author via bim_sdk.ProjectBuilder")
        for pat in forbidden_raw:
            if pat in src:
                fail(f"{proj.name}/build.py contains raw op string {pat!r}")
        if not (proj / "doc.oplog").is_file() or not (proj / "bim.sqlite").is_file():
            fail(f"{proj.name} missing regenerated doc.oplog or bim.sqlite")

    # Verify strict _schema == 4 and required kinds/props
    for proj in (HOUSE, CAMPUS):
        ents = json.loads(run_bim(["list", str(proj), "--json"]).stdout)["entities"]
        kinds: dict[str, int] = {}
        manual_openings = []
        for e in ents:
            k = e["kind"]
            kinds[k] = kinds.get(k, 0) + 1
            if k in ("SlabOpening", "RoofOpening"):
                manual_openings.append(e["id"])
        if manual_openings:
            fail(f"{proj.name} must have zero manual SlabOpening/RoofOpening, found: {manual_openings}")
        sample = json.loads(run_bim(["show", str(proj), ents[0]["id"], "--json"]).stdout)
        if sample["props"].get("_schema") != 4.0:
            fail(f"{proj.name} entity {ents[0]['id']} has _schema={sample['props'].get('_schema')}, expected 4")

        for req_kind in (
            "Phase", "DesignOption", "AssemblyDefinition", "AssemblyInstance",
            "Constraint", "Grid", "GradingPad", "Panelboard", "Circuit",
            "ScheduleTask", "SectionMarker",
        ):
            if kinds.get(req_kind, 0) < 1:
                fail(f"{proj.name} missing required capability kind `{req_kind}` (got {kinds})")

        # Verify curved arc wall, sloped slab, barrel-vault roof with eave_elevation
        has_arc = has_slope = has_vault = False
        for e in ents:
            if e["kind"] not in ("Wall", "Slab", "RoofPlane"):
                continue
            d = json.loads(run_bim(["show", str(proj), e["id"], "--json"]).stdout)["props"]
            if e["kind"] == "Wall" and d.get("arc_bulge"):
                has_arc = True
            if e["kind"] == "Slab" and (d.get("slope") or d.get("slope_angle")):
                has_slope = True
            if e["kind"] == "RoofPlane" and d.get("vault_radius") and "eave_elevation" in d:
                has_vault = True
        if not (has_arc and has_slope and has_vault):
            fail(f"{proj.name} missing geometry capability: arc={has_arc}, slope={has_slope}, vault={has_vault}")

    # Campus must have confined ModelLink (no '..') and 3-phase Panelboard
    c_ents = json.loads(run_bim(["list", str(CAMPUS), "--json"]).stdout)["entities"]
    link_ids = [e["id"] for e in c_ents if e["kind"] == "ModelLink"]
    if not link_ids:
        fail("oakridge-campus missing ModelLink")
    link_props = json.loads(run_bim(["show", str(CAMPUS), link_ids[0], "--json"]).stdout)["props"]
    if ".." in link_props.get("path", ""):
        fail(f"oakridge-campus ModelLink path must not contain '..': {link_props}")
    pb_3p = json.loads(run_bim(["show", str(CAMPUS), "PB_CAMPUS_3P", "--json"]).stdout)["props"]
    if pb_3p.get("phases") != 3.0:
        fail(f"oakridge-campus PB_CAMPUS_3P expected 3 phases, got {pb_3p.get('phases')}")
    h_ents = json.loads(run_bim(["list", str(HOUSE), "--json"]).stdout)["entities"]
    if not any(e["kind"] == "DetailMarker" for e in h_ents):
        fail("oakridge-house missing DetailMarker")
    print("    OK: schema=4, bim-sdk clean, 0 manual voids, all capabilities present")


def check_diagnostics_compliance_and_clashes() -> None:
    print("[2/10] Checking 0 GeometryDiagnostics, 0 violations (4 packs), 0 hard clashes")
    for label, proj, extra in [
        ("oakridge-house", HOUSE, []),
        ("oakridge-campus", CAMPUS, ["--link-root", str(EXAMPLES)]),
    ]:
        diag = json.loads(run_bim(["diagnostics", str(proj), *extra, "--json"]).stdout)
        if diag.get("diagnostics"):
            fail(f"{label} reported GeometryDiagnostics: {diag['diagnostics']}")

    for label, proj, option, extra in [
        ("house (OPT_GARDEN_ROOM)", HOUSE, "OPT_GARDEN_ROOM", []),
        ("house (OPT_CONSERVATORY)", HOUSE, "OPT_CONSERVATORY", []),
        ("campus (OPT_PAV_VAULT)", CAMPUS, "OPT_PAV_VAULT", ["--link-root", str(EXAMPLES)]),
    ]:
        for pack in ("ibc", "eurocode", "uk-regs", "accessibility"):
            res = json.loads(run_bim(["validate", str(proj), "--standard", pack, "--option", option, *extra, "--json"]).stdout)
            if res.get("violations") or res.get("dangling") or res.get("conflicts") or res.get("geometry_diagnostics"):
                fail(f"{label} validate {pack} failed: {json.dumps(res)[:1000]}")

    for label, proj, option, extra in [
        ("house (OPT_GARDEN_ROOM)", HOUSE, "OPT_GARDEN_ROOM", []),
        ("campus (OPT_PAV_VAULT)", CAMPUS, "OPT_PAV_VAULT", ["--link-root", str(EXAMPLES)]),
    ]:
        rep = json.loads(run_bim(["clash", str(proj), "--option", option, *extra, "--json"]).stdout)
        if rep.get("hard"):
            fail(f"{label} reported hard clashes: {json.dumps(rep['hard'])[:1000]}")
    print("    OK: 0 diagnostics, 0 violations across ibc/eurocode/uk-regs/accessibility, 0 hard clashes")


def check_trade_solvers() -> None:
    print("[3/10] Checking all 6 trade solvers (arch, struct, mep, energy, carbon, cost_schedule)")
    arch = json.loads(run_bim(["solve", str(HOUSE), "--trade", "arch", "--json"]).stdout)
    assert len(arch["rooms"]) >= 11, f"expected >= 11 rooms, got {len(arch['rooms'])}"

    st = json.loads(run_bim(["solve", str(HOUSE), "--trade", "struct", "--json"]).stdout)
    ps = st.get("punching_shear") or []
    assert len(ps) >= 1, f"expected non-empty punching_shear on SLAB_FIRST, got {ps}"
    for row in ps:
        assert row["utilization"] <= 1.0, f"punching shear failed: {row}"

    mep = json.loads(run_bim(["solve", str(HOUSE), "--trade", "mep", "--json"]).stdout)
    dr_segs = [s for s in mep["segments"] if s.get("service") == "drainage"]
    assert dr_segs, "missing drainage segments in mep solve"
    for s in dr_segs:
        assert s.get("invert_ok") is True and (s.get("slope") or 0.0) >= 0.0125, f"bad drainage segment: {s}"

    en = json.loads(run_bim(["solve", str(HOUSE), "--trade", "energy", "--json"]).stdout)
    assert en["heating_kwh_m2"] > 0.0 and en["solar_gain_kwh"] > 0.0, en

    cb = json.loads(run_bim(["solve", str(HOUSE), "--trade", "carbon", "--json"]).stdout)
    assert cb["total_kgco2e"] > 0.0 and cb["kgco2e_per_m2"] > 0.0, cb

    cs = json.loads(run_bim(["solve", str(HOUSE), "--trade", "cost_schedule", "--json"]).stdout)
    assert cs["total_cost"] > 0.0 and cs["duration_days"] > 0.0 and cs["critical_path"], cs
    print(
        f"    OK: rooms={len(arch['rooms'])}, punching_shear={len(ps)} (max util={max(r['utilization'] for r in ps):.3f}), "
        f"drain_slope_min={min(s['slope'] for s in dr_segs):.4f}, heating={en['heating_kwh_m2']:.1f} kWh/m2, "
        f"carbon={cb['total_kgco2e']:.0f} kgCO2e, cost={cs['total_cost']:.0f}, dur={cs['duration_days']:.0f}d"
    )


def check_visual_oracles_and_svg() -> None:
    print("[4/10] Checking native wgpu renders & sheet SVGs via visual_oracles.py")
    oracle_py = str(ORACLES / "py" / "bin" / "python")
    oracle_script = str(ROOT / "judges" / "visual_oracles.py")

    ext_png = TMP / "oakridge_ext.png"
    run_bim([
        "render", str(HOUSE), "--option", "OPT_GARDEN_ROOM",
        "--eye", "19,-14,10", "--target", "7.5,4.3,3.0",
        "--size", "640x400", "--out", str(ext_png),
    ])
    p = subprocess.run([oracle_py, "-I", "-B", oracle_script, "--image", str(ext_png), "--json"], capture_output=True, text=True)
    if p.returncode != 0:
        fail(f"visual_oracles failed on native exterior render:\n{p.stdout}\n{p.stderr}")

    cut_png = TMP / "oakridge_cut.png"
    run_bim([
        "render", str(HOUSE), "--option", "OPT_GARDEN_ROOM",
        "--eye", "6.25,-22.0,0.0", "--target", "6.25,0.0,0.0",
        "--section-box", "-1.0,-1.5,-1.9,13.5,9.0,10.5",
        "--size", "800x500", "--out", str(cut_png),
    ])
    p_cut = subprocess.run([oracle_py, "-I", "-B", oracle_script, "--image", str(cut_png), "--section-box", "--json"], capture_output=True, text=True)
    if p_cut.returncode != 0:
        fail(f"visual_oracles failed on section-box render:\n{p_cut.stdout}\n{p_cut.stderr}")

    for sname in ("A101", "A201", "A301"):
        svg_path = TMP / f"{sname}.svg"
        run_bim(["sheet", str(HOUSE), str(HOUSE / "sheets" / f"{sname}.json"), "--format", "svg", "--out", str(svg_path)])
        ps = subprocess.run([oracle_py, "-I", "-B", oracle_script, "--svg", str(svg_path), "--json"], capture_output=True, text=True)
        if ps.returncode != 0:
            fail(f"visual_oracles failed on sheet SVG {sname}:\n{ps.stdout}\n{ps.stderr}")
    print("    OK: native wgpu exterior + section-box + A101/A201/A301 SVGs pass visual_oracles.py")


def flatten_outline(reader: PdfReader) -> list[tuple[str, int]]:
    out: list[tuple[str, int]] = []
    def walk(seq):
        for item in seq:
            if isinstance(item, list):
                walk(item)
            else:
                out.append((str(item.title), reader.get_destination_page_number(item)))
    walk(reader.outline)
    return out


def check_pdf_booklet() -> None:
    print("[5/10] Checking unified two-pass ISO 129-1 multi-page PDF booklet via pypdf")
    sheets = [
        json.loads((HOUSE / "sheets" / f"{n}.json").read_text(encoding="utf-8"))
        for n in ("A101", "A201", "A301")
    ]
    set_path = TMP / "oakridge_booklet.json"
    set_path.write_text(json.dumps({"sheets": sheets}, ensure_ascii=False), encoding="utf-8")
    out_pdf = TMP / "oakridge_booklet.pdf"
    run_bim(["sheet", str(HOUSE), str(set_path), "--format", "pdf", "--out", str(out_pdf)])

    raw = out_pdf.read_bytes()
    if not raw.startswith(b"%PDF-1.7\n"):
        fail("booklet PDF missing %PDF-1.7 header")

    reader = PdfReader(str(out_pdf))
    if len(reader.pages) < 3:
        fail(f"expected >= 3 pages in booklet PDF, got {len(reader.pages)}")

    outlines = flatten_outline(reader)
    idx_map = {}
    for prefix in ("A101 ", "A201 ", "A301 "):
        matches = [p for t, p in outlines if t.startswith(prefix)]
        if not matches:
            fail(f"booklet PDF missing outline bookmark {prefix!r}: {outlines}")
        idx_map[prefix.strip()] = matches[0]

    # Verify clickable internal /Link annotations from A101 -> A201 (SEC_AA) and A101 -> A301 (DET_D1)
    hits: dict[int, int] = {}
    for a_ref in (reader.pages[idx_map["A101"]].get("/Annots") or []):
        a = a_ref.get_object()
        if a.get("/Subtype") == "/Link" and a.get("/Dest"):
            target_obj = a["/Dest"][0].get_object()
            idx = next((i for i, pg in enumerate(reader.pages) if pg.get_object() == target_obj), None)
            if idx is not None:
                hits[idx] = hits.get(idx, 0) + 1
    if hits.get(idx_map["A201"], 0) < 1:
        fail(f"A101 missing /Link to A201 (page {idx_map['A201']}): {hits}")
    if hits.get(idx_map["A301"], 0) < 1:
        fail(f"A101 missing /Link to A301 (page {idx_map['A301']}): {hits}")

    # Verify vector clip on A301 enlarged DetailMarker viewport
    a301_stream = reader.pages[idx_map["A301"]].get_contents().get_data().decode("latin1", errors="ignore")
    if not re.search(r"[-+]?\d+(?:\.\d+)?\s+[-+]?\d+(?:\.\d+)?\s+[-+]?\d+(?:\.\d+)?\s+[-+]?\d+(?:\.\d+)?\s+re\s+W\s+n", a301_stream):
        fail("A301 detail viewport missing `re W n` vector clip path")

    all_text = "\n".join((pg.extract_text() or "") for pg in reader.pages)
    for tok in ("Oakridge House", "Café", "m²", "°C", "£", "€", "Ω", "±°∅", "Résumé", "A101", "A201", "A301"):
        if tok not in all_text:
            fail(f"booklet PDF missing extracted Unicode token {tok!r}")
    print(f"    OK: {len(reader.pages)} pages, {len(raw)} bytes, outlines={outlines}, A101 links={hits}")


def check_ifc_roundtrip() -> None:
    print("[6/10] Checking IFC4X3_ADD2 export, ifcopenshell.validate & round-trip import")
    ifc_path = TMP / "oakridge.ifc"
    run_bim(["export", str(HOUSE), "--format", "ifc", "--out", str(ifc_path)])
    ifc = ifcopenshell.open(str(ifc_path))
    if ifc.schema_identifier != "IFC4X3_ADD2":
        fail(f"expected IFC4X3_ADD2, got {ifc.schema_identifier}")
    logger = ifcopenshell.validate.json_logger()
    ifcopenshell.validate.validate(ifc, logger)
    errors = [s for s in logger.statements if s.get("level") == "error"]
    if errors:
        fail(f"ifcopenshell.validate reported {len(errors)} error(s): {json.dumps(errors[:5])}")

    dst = TMP / "ifc_roundtrip"
    run_bim(["init", str(dst)])
    run_bim(["import", str(dst), str(ifc_path)])
    val = json.loads(run_bim(["validate", str(dst), "--json"]).stdout)
    if val.get("dangling"):
        fail(f"dangling refs after IFC import: {val['dangling']}")
    print(f"    OK: IFC4X3_ADD2 validated 0 errors ({ifc_path.stat().st_size} bytes), clean round-trip import")


def check_glb_and_gbxml() -> None:
    print("[7/10] Checking GLB (gltf-validator) and gbXML exports")
    glb_path = TMP / "oakridge.glb"
    run_bim(["export", str(HOUSE), "--format", "gltf", "--out", str(glb_path)])
    gv_script = ORACLES / "node" / "node_modules" / "gltf-validator" / "gltf_validator.js"
    # Use node API of gltf-validator
    gv_js = (
        f"const fs=require('fs'), gv=require({json.dumps(str(ORACLES / 'node' / 'node_modules' / 'gltf-validator'))});"
        f"gv.validateBytes(new Uint8Array(fs.readFileSync({json.dumps(str(glb_path))}))).then(r=>{{"
        f"const errs=(r.issues&&r.issues.numErrors)||0;"
        f"console.log(JSON.stringify({{numErrors:errs,numWarnings:(r.issues&&r.issues.numWarnings)||0,messages:(r.issues&&r.issues.messages||[]).slice(0,5)}}));"
        f"process.exit(errs>0?1:0);"
        f"}});"
    )
    gp = subprocess.run(["node", "-e", gv_js], capture_output=True, text=True)
    if gp.returncode != 0:
        fail(f"gltf-validator failed:\n{gp.stdout}\n{gp.stderr}")

    gbxml_path = TMP / "oakridge.xml"
    run_bim(["export", str(HOUSE), "--format", "gbxml", "--out", str(gbxml_path)])
    root = ET.parse(str(gbxml_path)).getroot()
    ns = {"g": "http://www.gbxml.org/schema"}
    if root.tag != "{http://www.gbxml.org/schema}gbXML":
        fail(f"unexpected gbXML root tag: {root.tag}")
    surfaces = root.findall(".//g:Surface", ns)
    spaces = root.findall(".//g:Space", ns)
    if not surfaces or not spaces:
        fail(f"gbXML missing surfaces/spaces: surfaces={len(surfaces)}, spaces={len(spaces)}")
    all_ids = {el.attrib["id"] for el in root.iter() if "id" in el.attrib}
    for ref_attr in ("constructionIdRef", "layerIdRef", "materialIdRef", "windowTypeIdRef", "zoneIdRef", "spaceIdRef"):
        for el in root.iter():
            if ref_attr in el.attrib and el.attrib[ref_attr] not in all_ids:
                fail(f"gbXML unresolved {ref_attr}={el.attrib[ref_attr]}")
    print(f"    OK: GLB 0 errors ({glb_path.stat().st_size}B), gbXML valid ({len(spaces)} spaces, {len(surfaces)} surfaces)")


def check_bcf() -> None:
    print("[8/10] Checking BCF 3.0 export & XSD schema validation")
    work = TMP / "bcf_house"
    shutil.copytree(HOUSE, work)
    vp = json.dumps({
        "eye": [18.0, -12.0, 9.0],
        "target": [7.5, 4.3, 3.0],
        "fov": 50.0,
        "section_box": [-1.0, -2.0, -1.0, 17.0, 11.5, 10.5],
        "selection": ["W_G_SOUTH"],
    })
    guid = run_bim(["bcf", str(work), "create", "--title", "Extension curved wall check", "--entity", "W_EXT_ARC_E", "--viewpoint", vp]).stdout.strip()
    bcf_path = TMP / "oakridge.bcf"
    run_bim(["bcf", str(work), "export", str(bcf_path)])

    xsd_dir = ORACLES / "bcf-xsd"
    schemas = {
        "version": xmlschema.XMLSchema(str(xsd_dir / "version.xsd")),
        "extensions": xmlschema.XMLSchema(str(xsd_dir / "extensions.xsd")),
        "markup": xmlschema.XMLSchema(str(xsd_dir / "markup.xsd")),
        "visinfo": xmlschema.XMLSchema(str(xsd_dir / "visinfo.xsd")),
    }
    with zipfile.ZipFile(str(bcf_path), "r") as zf:
        names = zf.namelist()
        schemas["version"].validate(zf.read("bcf.version"))
        if "extensions.xml" in names:
            schemas["extensions"].validate(zf.read("extensions.xml"))
        for n in names:
            if n.endswith("/markup.bcf"):
                schemas["markup"].validate(zf.read(n))
            elif n.endswith(".bcfv"):
                schemas["visinfo"].validate(zf.read(n))
        snap = f"{guid}/snapshot.png"
        if snap not in names:
            fail(f"BCF missing snapshot {snap}")
        png = zf.read(snap)
        if not png.startswith(b"\x89PNG\r\n\x1a\n") or len(png) < 1024:
            fail(f"invalid BCF PNG snapshot ({len(png)} bytes)")
        w, h = struct.unpack(">II", png[16:24])
    print(f"    OK: BCF 3.0 XSD valid + snapshot PNG ({w}x{h}, {len(png)}B)")


def generate_test_certs(out_dir: Path) -> tuple[Path, Path, Path]:
    ca_key = out_dir / "ca.key"
    ca_pem = out_dir / "ca.pem"
    srv_key = out_dir / "server.key"
    srv_csr = out_dir / "server.csr"
    srv_pem = out_dir / "server.pem"
    ext_cfg = out_dir / "server_ext.cnf"
    ext_cfg.write_text(
        "basicConstraints=CA:FALSE\n"
        "extendedKeyUsage=serverAuth\n"
        "subjectAltName=IP:127.0.0.1,DNS:localhost\n",
        encoding="utf-8",
    )
    for cmd in (
        ["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(ca_key)],
        ["openssl", "req", "-x509", "-new", "-key", str(ca_key), "-sha256", "-days", "1", "-subj", "/CN=OpenBIM T30.1 CA", "-out", str(ca_pem)],
        ["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(srv_key)],
        ["openssl", "req", "-new", "-key", str(srv_key), "-subj", "/CN=127.0.0.1", "-out", str(srv_csr)],
        ["openssl", "x509", "-req", "-in", str(srv_csr), "-CA", str(ca_pem), "-CAkey", str(ca_key), "-CAcreateserial", "-out", str(srv_pem), "-days", "1", "-sha256", "-extfile", str(ext_cfg)],
    ):
        p = subprocess.run(cmd, capture_output=True, text=True)
        if p.returncode != 0:
            fail(f"openssl failed ({' '.join(cmd)}): {p.stderr}")
    return ca_pem, srv_pem, srv_key


def check_wss_auth_branch_merge() -> None:
    print("[9/10] Checking wss:// TLS in-protocol auth branch push/pull & semantic merge --review")
    ca_pem, srv_pem, srv_key_pem = generate_test_certs(TMP)
    srv_dir = TMP / "wss_srv"
    peer_a = TMP / "wss_peer_a"
    peer_b = TMP / "wss_peer_b"
    shutil.copytree(HOUSE, srv_dir)
    run_bim(["init", str(peer_a)])
    run_bim(["init", str(peer_b)])

    auth_cfg = TMP / "auth.json"
    auth_cfg.write_text(
        json.dumps({
            "tokens": {
                "tok-golden": {
                    "user": "lead",
                    "disciplines": ["arch", "struct", "mep", "site", "annotation"],
                    "role": "write",
                    "branches": ["main", "feat/porch-note"],
                }
            }
        }),
        encoding="utf-8",
    )

    proc = subprocess.Popen(
        [BIM, "sync", "serve", str(srv_dir), "--port", "0", "--tls-cert", str(srv_pem), "--tls-key", str(srv_key_pem), "--auth-config", str(auth_cfg)],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    try:
        line = proc.stdout.readline().strip()
        if not line.startswith("listening "):
            fail(f"bim sync serve failed to start: {line!r} / {proc.stderr.read()}")
        port = int(line.split()[1])
        url = f"wss://127.0.0.1:{port}"
        env = {"BIMS_TLS_CA": str(ca_pem)}

        # Invalid token must be rejected
        run_bim(["sync", str(peer_a), url, "--token", "bad-tok", "--branch", "main"], expect=(2,), env=env)

        # Peer A pulls main, creates branch feat/porch-note, adds a Point note, pushes branch
        run_bim(["sync", str(peer_a), url, "--token", "tok-golden", "--branch", "main"], env=env)
        run_bim(["branch", str(peer_a), "feat/porch-note"])
        run_bim(["checkout", str(peer_a), "feat/porch-note"])
        op_file = TMP / "branch_op.json"
        op_file.write_text(json.dumps({"schema": 4, "ops": [
            {"op": "create", "id": "PT_BRANCH_CHK", "kind": "Point", "props": {"x": 5.0, "y": -1.5, "z": 0.0}},
        ]}), encoding="utf-8")
        run_bim(["apply", str(peer_a), str(op_file)])
        run_bim(["commit", str(peer_a), "-m", "Add porch datum point on feature branch"])
        run_bim(["sync", str(peer_a), url, "--token", "tok-golden", "--branch", "feat/porch-note"], env=env)

        # Peer B pulls main and feat/porch-note, runs semantic merge --review --json, merges cleanly
        run_bim(["sync", str(peer_b), url, "--token", "tok-golden", "--branch", "main"], env=env)
        run_bim(["branch", str(peer_b), "feat/porch-note"])
        run_bim(["checkout", str(peer_b), "feat/porch-note"])
        run_bim(["sync", str(peer_b), url, "--token", "tok-golden", "--branch", "feat/porch-note"], env=env)
        run_bim(["checkout", str(peer_b), "main"])
        rev = json.loads(run_bim(["merge", str(peer_b), "feat/porch-note", "--review", "--json"]).stdout)
        if rev.get("added_hard_clashes") or rev.get("added_violations") or rev.get("added_geometry_diagnostics"):
            fail(f"unexpected regression in merge review: {rev}")
        run_bim(["merge", str(peer_b), "feat/porch-note"])
        ents = {e["id"] for e in json.loads(run_bim(["list", str(peer_b), "--json"]).stdout)["entities"]}
        if "PT_BRANCH_CHK" not in ents:
            fail("PT_BRANCH_CHK missing after wss:// branch merge")
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    print("    OK: wss:// TLS 401 reject + branch push/pull + clean merge --review")


def main() -> None:
    check_schema_and_sdk_authoring()
    check_diagnostics_compliance_and_clashes()
    check_trade_solvers()
    check_visual_oracles_and_svg()
    check_pdf_booklet()
    check_ifc_roundtrip()
    check_glb_and_gbxml()
    check_bcf()
    check_wss_auth_branch_merge()
    print("[10/10] Python golden gate checks complete!")


if __name__ == "__main__":
    main()
