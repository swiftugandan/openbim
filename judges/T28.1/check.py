#!/usr/bin/env python3
"""End-to-end Python verification checks for T28.1 (plugins ABI 1.0.0, signing, geometry-provider, SDK)."""

from __future__ import annotations

import json
import math
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(sys.argv[1]).resolve()
BIM_BIN = Path(sys.argv[2]).resolve()
BEACON_WASM = Path(sys.argv[3]).resolve()
GEN_WASM = Path(sys.argv[4]).resolve()
HELPER_BIN = Path(sys.argv[5]).resolve()

sys.path.insert(0, str(ROOT / "crates" / "bim-sdk" / "python"))

from bim_sdk import (  # noqa: E402
    BimSdkError,
    DisplayUnits,
    HatchPattern,
    LayerRole,
    MepMedium,
    MepService,
    OpeningKind,
    PanelStyle,
    PortKind,
    ProjectBuilder,
    RoofFraming,
    StairStructure,
    Swing,
    Texture,
    rect_boundary,
)


def run(cmd: list[str], expect: int | None = 0) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if expect is not None and proc.returncode != expect:
        raise AssertionError(
            f"command {cmd!r} exited {proc.returncode}, expected {expect}\n"
            f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return proc


def check_geometry_provider_and_signing(work: Path) -> None:
    proj = work / "beacon_proj"
    run([str(BIM_BIN), "init", str(proj)])

    pkg = proj / "plugins" / "beacon"
    pkg.mkdir(parents=True)
    shutil.copy2(BEACON_WASM, pkg / "beacon.wasm")
    manifest = {
        "package": "beacon",
        "version": "1.0.0",
        "abi": "openbim:trade@^1.0",
        "kinds": {
            "beacon:Tower": {
                "props": {
                    "x": "num",
                    "y": "num",
                    "z": "num",
                    "radius": "num",
                    "height": "num",
                }
            }
        },
        "engine": "beacon.wasm",
    }
    manifest_path = pkg / "trade.json"
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")

    # 1. Unsigned package reports signed: false and abi.
    pl = json.loads(run([str(BIM_BIN), "plugin", "list", str(proj), "--json"]).stdout)
    assert len(pl["packages"]) == 1, pl
    assert pl["packages"][0]["name"] == "beacon", pl
    assert pl["packages"][0]["abi"] == "openbim:trade@^1.0", pl
    assert pl["packages"][0]["signed"] is False, pl

    # 2. Sign package deterministically via Ed25519 helper; verify signed: true.
    run([str(HELPER_BIN), "sign", str(pkg), "19"])
    assert run([str(HELPER_BIN), "verify", str(pkg)]).stdout.strip() == "signed"
    pl_signed = json.loads(run([str(BIM_BIN), "plugin", "list", str(proj), "--json"]).stdout)
    assert pl_signed["packages"][0]["signed"] is True, pl_signed

    # 3. Author ground level + beacon:Tower via Python SDK extension helper (no box/segment template!).
    b = ProjectBuilder()
    b.level("L0", 0.0, name="Ground")
    b.extension("B1", "beacon:Tower", {"x": 2.0, "y": 2.0, "z": 0.0, "radius": 0.8, "height": 4.0})
    b.build_into(proj, bim_bin=BIM_BIN, init=False)

    # 4. Verify custom 3D mesh rendered via bim render + picked as B1.
    png_out = work / "beacon.png"
    ids_out = work / "beacon_ids.png"
    pick = run([
        str(BIM_BIN), "render", str(proj),
        "--eye", "7,-3,5", "--target", "2,2,2",
        "--size", "320x240", "--out", str(png_out), "--ids", str(ids_out),
        "--pick", "160,120", "--quality", "interactive",
    ])
    assert png_out.stat().st_size > 1000, "rendered PNG unexpectedly small"
    assert pick.stdout.strip() == "B1", f"expected pick B1, got {pick.stdout!r}"

    # 5. Verify custom multi-material mesh exported to glTF (2 distinct materials!).
    gltf_out = work / "beacon.gltf"
    run([str(BIM_BIN), "export", str(proj), "--format", "gltf", "--out", str(gltf_out)])
    gltf = json.loads(gltf_out.read_text(encoding="utf-8"))
    beacon_nodes = [n for n in gltf.get("nodes", []) if n.get("name") == "B1" or n.get("extras", {}).get("id") == "B1"]
    assert beacon_nodes, f"beacon node missing from glTF: {gltf.get('nodes')}"
    assert len(gltf.get("materials", [])) >= 2, f"expected >=2 materials for custom multi-material mesh, got {gltf.get('materials')}"

    # 6. Verify custom 2D vector IR symbology rendered via bim export --format svg.
    svg_out = work / "beacon_plan.svg"
    run([str(BIM_BIN), "export", str(proj), "--format", "svg", "--view", "plan:L0@1.2", "--out", str(svg_out)])
    svg_text = svg_out.read_text(encoding="utf-8")
    assert 'data-entity="B1"' in svg_text, "SVG missing custom geometry-provider entity B1"
    assert "BCN" in svg_text, "SVG missing custom geometry-provider 2D text label BCN"

    # 7. Tampered manifest exits 2.
    saved_manifest = manifest_path.read_text(encoding="utf-8")
    tampered_manifest = json.loads(saved_manifest)
    tampered_manifest["version"] = "1.0.1"
    manifest_path.write_text(json.dumps(tampered_manifest), encoding="utf-8")
    bad_m = run([str(BIM_BIN), "plugin", "list", str(proj), "--json"], expect=2)
    assert "signature verification failed" in bad_m.stderr, bad_m.stderr

    # 8. Restore manifest, tamper .wasm binary -> exits 2.
    manifest_path.write_text(saved_manifest, encoding="utf-8")
    saved_wasm = (pkg / "beacon.wasm").read_bytes()
    tampered = bytearray(saved_wasm)
    tampered[-1] ^= 0xFF
    (pkg / "beacon.wasm").write_bytes(bytes(tampered))
    bad_w = run([str(BIM_BIN), "plugin", "list", str(proj), "--json"], expect=2)
    assert "signature verification failed" in bad_w.stderr, bad_w.stderr
    (pkg / "beacon.wasm").write_bytes(saved_wasm)

    # 9. Incompatible semver ABI ranges exit 2.
    for bad_abi in ["openbim:trade@^2.0", "openbim:trade@0.1.0", "openbim:trade@>=1.0 <2.0"]:
        bad_pkg = proj / "plugins" / "badabi"
        bad_pkg.mkdir(parents=True, exist_ok=True)
        (bad_pkg / "trade.json").write_text(
            json.dumps({"package": "badabi", "version": "1.0.0", "abi": bad_abi, "kinds": {}}),
            encoding="utf-8",
        )
        r = run([str(BIM_BIN), "plugin", "list", str(proj), "--json"], expect=2)
        assert "unsupported abi" in r.stderr, f"{bad_abi}: {r.stderr}"
        shutil.rmtree(bad_pkg)


def check_generator(work: Path) -> None:
    proj = work / "gen_proj"
    run([str(BIM_BIN), "init", str(proj)])

    # Valid generator ops batch.
    valid_res = run([str(HELPER_BIN), "gen-ops", str(GEN_WASM), '{"mode":"valid","length":7.5}'])
    ops_path = work / "gen_valid.json"
    ops_path.write_text(valid_res.stdout, encoding="utf-8")
    run([str(BIM_BIN), "apply", str(proj), str(ops_path)])
    h = run([str(BIM_BIN), "hash", str(proj)]).stdout.strip()
    assert len(h) == 16 and all(c in "0123456789abcdef" for c in h), h
    gw1 = json.loads(run([str(BIM_BIN), "show", str(proj), "GW1", "--json"]).stdout)
    assert gw1["kind"] == "Wall" and gw1["props"]["x2"] == 7.5, gw1

    # Invalid generator ops rejected strictly (exit 2).
    for mode in ["invalid_prop", "invalid_kind", "invalid_schema"]:
        r = run([str(HELPER_BIN), "gen-ops", str(GEN_WASM), json.dumps({"mode": mode})], expect=2)
        assert "invalid generated ops" in r.stderr, f"{mode}: {r.stderr}"


def check_sdks(work: Path) -> None:
    # Rust SDK building.
    rust_ops = work / "rust_house.json"
    run([str(HELPER_BIN), "sdk-house", str(rust_ops)])
    rust_proj = work / "rust_house_proj"
    run([str(BIM_BIN), "init", str(rust_proj)])
    run([str(BIM_BIN), "apply", str(rust_proj), str(rust_ops)])
    rh = run([str(BIM_BIN), "hash", str(rust_proj)]).stdout.strip()
    assert len(rh) == 16, rh
    run([str(BIM_BIN), "validate", str(rust_proj), "--json"], expect=0)

    # Python SDK building (identical rich multi-element building, zero raw op strings).
    b = ProjectBuilder()
    site = b.site(
        "S1",
        name="Oakridge SDK Test",
        display_units=DisplayUnits.M,
        latitude=51.5074,
        longitude=-0.1278,
        terrain_vertices=[(-10.0, -10.0, 0.0), (20.0, -10.0, 0.0), (20.0, 20.0, 0.0), (-10.0, 20.0, 0.0)],
        terrain_triangles=[(0, 1, 2), (0, 2, 3)],
        earth_depth=2.0,
    )
    b.grading_pad("GP1", site, 0.0, rect_boundary(-2.0, -2.0, 10.0, 8.0), batter_slope=1.5)
    l0 = b.level("L0", 0.0, name="Ground Floor")
    l1 = b.level("L1", 3.0, name="First Floor")
    brick = b.material("M_BRICK", "Facing Brick", density=1800.0, conductivity=0.77, embodied_carbon=0.24, cost_rate=130.0, texture=Texture.BRICK, hatch_pattern=HatchPattern.BRICK, base_color="#a5523b")
    conc = b.material("M_CONC", "Concrete", density=2400.0, conductivity=1.4, embodied_carbon=0.15, cost_rate=110.0, texture=Texture.CONCRETE, hatch_pattern=HatchPattern.CONCRETE, base_color="#9ca3af")
    timber = b.material("M_TIMBER", "Oak Timber", density=650.0, conductivity=0.13, texture=Texture.WOOD, hatch_pattern=HatchPattern.WOOD, base_color="#8b5a2b")
    wt = b.wall_type("WT_EXT").layer(0.102, brick, LayerRole.CLADDING).layer(0.15, conc, LayerRole.CORE)
    ph1 = b.phase("PH1", "Construction", 1.0)
    task1 = b.schedule_task("T1", "1.1", "Structure", 0.0, 30.0)

    w1 = b.wall("W1", l0, (0.0, 0.0), (8.0, 0.0), 3.0, wt).phase_created(ph1).wbs_task(task1)
    b.wall("W2", l0, (8.0, 0.0), (8.0, 6.0), 3.0, wt).phase_created(ph1).wbs_task(task1)
    b.wall("W3", l0, (8.0, 6.0), (0.0, 6.0), 3.0, wt).phase_created(ph1).wbs_task(task1)
    b.wall("W4", l0, (0.0, 6.0), (0.0, 0.0), 3.0, wt).phase_created(ph1).wbs_task(task1)
    b.opening("D1", w1, OpeningKind.DOOR, 1.0, 0.0, 0.9, 2.1, swing=Swing.LEFT_IN, panel_style=PanelStyle.HALF_GLAZED, tag="D1")
    b.opening("WIN1", w1, OpeningKind.WINDOW, 4.0, 0.9, 1.5, 1.2, mullions_x=2, mullions_y=1, lintel=True, sill_projection=0.06, tag="W1")
    b.slab("SL0", l0, rect_boundary(0.0, 0.0, 8.0, 6.0), 0.2, material=conc)
    roof = b.roof("R1", l1, material=brick, framing=RoofFraming.RAFTERS, gutter=True, ridge_cap=True)
    b.roof_plane("RP_S", roof, rect_boundary(-0.3, -0.3, 8.3, 3.0), 0.5, math.pi / 2.0, 0.2, eave_elevation=0.0)
    b.roof_plane("RP_N", roof, rect_boundary(-0.3, 3.0, 8.3, 6.3), 0.5, -math.pi / 2.0, 0.2, eave_elevation=0.0)
    b.chimney("CH1", l0, (7.2, 5.2), 0.6, 0.6, brick, height=5.2, flue_count=1, flashing=True)
    st = b.stair("ST1", l0, l1, structure=StairStructure.WAIST_SLAB, material=timber)
    b.stair_flight("SF1", st, (1.5, 2.0), 0.0, 1.0, 16, 0.26)
    sys_el = b.mep_system("ELEC", "Mains Power", MepService.ELECTRICAL, MepMedium.ELECTRICITY)
    pnl = b.panelboard("PNL1", sys_el, l0, (0.5, 5.4, 1.5), 230.0, 100.0, phases=1, demand_factor=0.8, circuit_breaker_amps=100.0)
    ld = b.port("LD1", sys_el, PortKind.SINK, at=(4.0, 5.2, 2.4))
    b.circuit("C1", pnl, 230.0, [ld], [1500.0], 2.5e-6, 1.68e-8, 12.0)
    b.space("SP1", l0, (4.0, 3.0), "Living")

    py_proj = work / "py_house_proj"
    b.build_into(py_proj, bim_bin=BIM_BIN)
    ph = run([str(BIM_BIN), "hash", str(py_proj)]).stdout.strip()
    assert len(ph) == 16, ph
    run([str(BIM_BIN), "validate", str(py_proj), "--json"], expect=0)
    assert rh == ph, f"Rust SDK hash {rh} != Python SDK hash {ph}"

    # Verify Python client-side validation rejects invalid inputs.
    for desc, fn in [
        ("nan", lambda pb: pb.level("L", float("nan"))),
        ("bad_enum", lambda pb: pb.site("S", display_units="furlongs")),
        ("wrong_ref", lambda pb: pb.wall("W", pb.level("L", 0.0), (0, 0), (1, 0), 3.0, pb.material("M", "Brick"))),
    ]:
        pb = ProjectBuilder()
        fn(pb)
        try:
            pb.to_ops_json()
        except BimSdkError:
            pass
        else:
            raise AssertionError(f"Python SDK failed to reject {desc}")


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="bim-t28-1-") as tmp:
        work = Path(tmp)
        check_geometry_provider_and_signing(work)
        check_generator(work)
        check_sdks(work)
    print("T28.1 PASS")


if __name__ == "__main__":
    main()
