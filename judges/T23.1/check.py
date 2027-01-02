#!/usr/bin/env python3
"""End-to-end verification checks for T23.1 (pure stdlib, no external deps)."""

from __future__ import annotations

import glob
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import zlib


def fail(msg: str) -> None:
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def decode_rgb_png(path: str) -> tuple[int, int, bytes]:
    """Decodes an 8-bit non-interlaced RGB PNG into top-down packed RGB bytes."""
    with open(path, "rb") as f:
        data = f.read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        fail(f"not a PNG: {path}")
    pos = 8
    width = height = 0
    bit_depth = color_type = 0
    idat = bytearray()
    while pos < len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        chunk = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            width, height, bit_depth, color_type, _, _, interlace = struct.unpack(">IIBBBBB", chunk)
            if bit_depth != 8 or color_type != 2 or interlace != 0:
                fail(f"unsupported PNG format in {path}: bd={bit_depth} ct={color_type} il={interlace}")
        elif ctype == b"IDAT":
            idat.extend(chunk)
        elif ctype == b"IEND":
            break

    raw = zlib.decompress(bytes(idat))
    bpp = 3
    stride = width * bpp
    out = bytearray(height * stride)

    def paeth(a: int, b: int, c: int) -> int:
        p = a + b - c
        pa = abs(p - a)
        pb = abs(p - b)
        pc = abs(p - c)
        if pa <= pb and pa <= pc:
            return a
        if pb <= pc:
            return b
        return c

    in_pos = 0
    for y in range(height):
        ftype = raw[in_pos]
        in_pos += 1
        row_off = y * stride
        for x in range(stride):
            v = raw[in_pos + x]
            left = out[row_off + x - bpp] if x >= bpp else 0
            up = out[row_off - stride + x] if y > 0 else 0
            up_left = out[row_off - stride + x - bpp] if (y > 0 and x >= bpp) else 0
            if ftype == 0:
                out[row_off + x] = v
            elif ftype == 1:
                out[row_off + x] = (v + left) & 0xFF
            elif ftype == 2:
                out[row_off + x] = (v + up) & 0xFF
            elif ftype == 3:
                out[row_off + x] = (v + ((left + up) >> 1)) & 0xFF
            elif ftype == 4:
                out[row_off + x] = (v + paeth(left, up, up_left)) & 0xFF
            else:
                fail(f"invalid PNG filter {ftype} in {path}")
        in_pos += stride
    return width, height, bytes(out)


def lum(rgb: bytes, w: int, x: int, y: int) -> float:
    i = (y * w + x) * 3
    return 0.2126 * rgb[i] + 0.7152 * rgb[i + 1] + 0.0722 * rgb[i + 2]


def run_bim(bim: str, args: list[str], expect_code: int = 0) -> subprocess.CompletedProcess[str]:
    proc = subprocess.run([bim, *args], text=True, capture_output=True)
    if proc.returncode != expect_code:
        fail(
            f"bim {' '.join(args)} returned {proc.returncode}, expected {expect_code}\n"
            f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return proc


def check_shaders_and_source(root: str, target_dir: str) -> None:
    manifests = sorted(
        glob.glob(os.path.join(target_dir, "debug", "build", "bim-shaders-*", "out", "shaders_manifest.json")),
        key=os.path.getmtime,
    )
    if not manifests:
        fail("shaders_manifest.json not found in CARGO_TARGET_DIR/debug/build/bim-shaders-*/out/")
    with open(manifests[-1], "r", encoding="utf-8") as f:
        manifest = json.load(f)

    modules = manifest.get("modules", {})
    expected_mods = ["pbr", "shadow", "pick", "cap", "sky", "outline", "composite"]
    for name in expected_mods:
        if name not in modules:
            fail(f"missing shader module `{name}` in manifest")
        entry = modules[name]
        wgsl = entry.get("wgsl", "")
        glsl_map = entry.get("glsl", {})
        if not wgsl or not glsl_map:
            fail(f"empty wgsl/glsl for shader module `{name}`")
        for ep, gsrc in glsl_map.items():
            if not gsrc.startswith("#version 300 es"):
                fail(f"{name}::{ep} missing #version 300 es")
            if "buffer " in gsrc:
                fail(f"{name}::{ep} contains SSBO `buffer ` incompatible with WebGL2")

    pbr_wgsl = modules["pbr"]["wgsl"]
    pbr_frag = modules["pbr"]["glsl"]["fs_geom_mrt"]
    for marker in ("fwidth(", "aces_filmic", "linear_to_srgb", "ENTITY_FLAG_SITE"):
        if marker not in pbr_wgsl:
            fail(f"pbr WGSL missing `{marker}`")
    for marker in ("fwidth(", "aces_filmic", "linear_to_srgb", "texelFetch", "textureSize", "discard;"):
        if marker not in pbr_frag:
            fail(f"pbr GLSL fs_geom_mrt missing `{marker}`")
    for tid in range(1, 7):
        if f"tex_id == {tid}u" not in pbr_wgsl:
            fail(f"pbr WGSL missing procedural texture branch tex_id == {tid}u")
    print("  [ok] bim-shaders WGSL validation + GLSL ES 3.00 parity (7 modules)")

    # Verify RenderScene stores ONLY canonical instanced buffers (zero flat world-space buffers).
    lib_rs = open(os.path.join(root, "crates", "bim-render", "src", "lib.rs"), encoding="utf-8").read()
    m = re.search(r"pub struct RenderScene\s*\{(.*?)\n\}", lib_rs, re.S)
    if not m:
        fail("could not find `pub struct RenderScene` in bim-render/src/lib.rs")
    body = m.group(1)
    for req in (
        "family_positions:",
        "family_normals:",
        "family_indices:",
        "family_triangle_material:",
        "family_ranges:",
        "instances:",
        "instance_mesh:",
        "instance_entity:",
        "materials:",
        "entity_flags:",
    ):
        if req not in body:
            fail(f"RenderScene missing canonical field `{req}`")
    for banned in (
        r"\bpositions\s*:",
        r"\bnormals\s*:",
        r"\bindices\s*:",
        r"\btriangle_entity\s*:",
        r"\btriangle_material\s*:",
    ):
        if re.search(banned, body):
            fail(f"RenderScene still has flat world-space buffer field matching `{banned}`")
    for banned_fn in (
        "pub fn positions(",
        "pub fn normals(",
        "pub fn indices(",
        "pub fn triangle_entity(",
        "pub fn triangle_material(",
    ):
        if banned_fn in lib_rs:
            fail(f"RenderScene still exposes flat world-space accessor `{banned_fn}`")

    gpu_rs = open(os.path.join(root, "crates", "bim-render", "src", "gpu.rs"), encoding="utf-8").read()
    if "const GEOM_SHADER" in gpu_rs or "const COMPOSITE_SHADER" in gpu_rs:
        fail("gpu.rs still contains duplicate inline shader constants")
    for used in ("bim_shaders::PBR_WGSL", "bim_shaders::SHADOW_WGSL", "bim_shaders::CAP_WGSL", "bim_shaders::COMPOSITE_WGSL"):
        if used not in gpu_rs:
            fail(f"gpu.rs does not consume `{used}`")
    print("  [ok] RenderScene strictly canonical instanced buffers + gpu.rs uses bim-shaders")


def apply_ops(bim: str, proj: str, ops: list[dict]) -> None:
    ops_path = os.path.join(proj, "_ops.json")
    with open(ops_path, "w", encoding="utf-8") as f:
        json.dump({"schema": 4, "ops": ops}, f)
    run_bim(bim, ["apply", proj, ops_path])


def check_oblique_moire(bim: str, tmp: str) -> None:
    proj = os.path.join(tmp, "moire")
    run_bim(bim, ["init", proj])
    ops = [
        {"op": "create", "id": "L0", "kind": "Level", "props": {"name": "L0", "elevation": 0.0}},
        {"op": "create", "id": "M_BRICK", "kind": "Material", "props": {"name": "Brick", "base_color": [0.55, 0.20, 0.14, 1.0], "roughness": 0.85, "texture": "brick", "texture_scale": 0.85}},
        {"op": "create", "id": "M_SLATE", "kind": "Material", "props": {"name": "Slate", "base_color": [0.24, 0.27, 0.31, 1.0], "roughness": 0.60, "texture": "slate", "texture_scale": 0.90}},
        {"op": "create", "id": "WT", "kind": "WallType", "props": {"layer_thickness": [0.25], "layer_material": [{"ref": "M_BRICK"}], "layer_role": ["core"]}},
        {"op": "create", "id": "W1", "kind": "Wall", "props": {"type": {"ref": "WT"}, "level": {"ref": "L0"}, "x1": 0.0, "y1": 0.0, "x2": 28.0, "y2": 0.0, "height": 3.2}},
        {"op": "create", "id": "S1", "kind": "Slab", "props": {"level": {"ref": "L0"}, "thickness": 0.20, "material": {"ref": "M_SLATE"}, "boundary": [0.0, 0.0, 28.0, 0.0, 28.0, 12.0, 0.0, 12.0]}},
    ]
    apply_ops(bim, proj, ops)

    out_png = os.path.join(tmp, "oblique.png")
    ids_png = os.path.join(tmp, "oblique_ids.png")
    run_bim(bim, [
        "render", proj,
        "--eye", "-1.8,4.0,1.6",
        "--target", "24.0,1.5,1.2",
        "--size", "640x360",
        "--out", out_png,
        "--ids", ids_png,
        "--style", "realistic",
        "--quality", "presentation",
        "--sun", "145,42",
    ])
    w, h, rgb = decode_rgb_png(out_png)
    _, _, ids = decode_rgb_png(ids_png)

    def region_hf(x0: int, y0: int, x1: int, y1: int, target_id: int | None = None) -> tuple[float, int]:
        total = 0.0
        count = 0
        for y in range(max(1, y0), min(h - 1, y1)):
            for x in range(max(1, x0), min(w - 1, x1)):
                if target_id is not None:
                    i = (y * w + x) * 3
                    eid = ids[i] | (ids[i + 1] << 8) | (ids[i + 2] << 16)
                    if eid != target_id:
                        continue
                    # Skip 1px entity boundary edges so we measure interior texture aliasing only.
                    edge = False
                    for dx, dy in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                        ni = ((y + dy) * w + (x + dx)) * 3
                        neid = ids[ni] | (ids[ni + 1] << 8) | (ids[ni + 2] << 16)
                        if neid != eid:
                            edge = True
                            break
                    if edge:
                        continue
                c = lum(rgb, w, x, y)
                avg4 = 0.25 * (
                    lum(rgb, w, x - 1, y)
                    + lum(rgb, w, x + 1, y)
                    + lum(rgb, w, x, y - 1)
                    + lum(rgb, w, x, y + 1)
                )
                total += abs(c - avg4)
                count += 1
        return (total / count if count else 0.0), count

    # Find wall and slab entity IDs from pixels in expected screen areas.
    def id_at(px: int, py: int) -> int:
        i = (py * w + px) * 3
        return ids[i] | (ids[i + 1] << 8) | (ids[i + 2] << 16)

    wall_id = id_at(430, 130)
    slab_id = id_at(320, 290)
    if wall_id == 0 or slab_id == 0 or wall_id == slab_id:
        fail(f"unexpected entity IDs in oblique scene: wall_id={wall_id} slab_id={slab_id}")

    far_brick_hf, nb = region_hf(240, 120, 390, 210, wall_id)
    far_slate_hf, ns = region_hf(240, 195, 420, 260, slab_id)
    if nb < 200 or ns < 200:
        fail(f"insufficient oblique interior samples: brick={nb}, slate={ns}")
    if far_brick_hf > 6.5:
        fail(f"excessive high-frequency aliasing energy on oblique brick: {far_brick_hf:.2f}")
    if far_slate_hf > 5.0:
        fail(f"excessive high-frequency aliasing energy on oblique slate: {far_slate_hf:.2f}")
    print(f"  [ok] oblique fwidth-AA triplanar textures: brick HF={far_brick_hf:.2f} (n={nb}), slate HF={far_slate_hf:.2f} (n={ns})")


def check_horizon_skirt(bim: str, tmp: str) -> None:
    proj = os.path.join(tmp, "skirt")
    run_bim(bim, ["init", proj])
    ops = [
        {"op": "create", "id": "L0", "kind": "Level", "props": {"name": "L0", "elevation": 0.0}},
        {
            "op": "create", "id": "SITE", "kind": "Site",
            "props": {
                "name": "Plot",
                "ground_elevation": 0.0,
                "earth_depth": 2.0,
                "terrain_vertices": [-12.0, -12.0, 0.0, 12.0, -12.0, 0.0, 12.0, 12.0, 0.0, -12.0, 12.0, 0.0],
                "terrain_triangles": [0, 1, 2, 0, 2, 3],
            },
        },
        {"op": "create", "id": "M_CONC", "kind": "Material", "props": {"name": "Conc", "base_color": [0.72, 0.72, 0.70, 1.0], "roughness": 0.8}},
        {"op": "create", "id": "PAD", "kind": "Slab", "props": {"level": {"ref": "L0"}, "thickness": 0.4, "material": {"ref": "M_CONC"}, "boundary": [-2.0, -2.0, 2.0, -2.0, 2.0, 2.0, -2.0, 2.0]}},
    ]
    apply_ops(bim, proj, ops)

    # 1. Unclipped horizon view looking across terrain corners (earth_depth = 2.0 m skirt must NOT show!).
    unclip_png = os.path.join(tmp, "skirt_unclipped.png")
    unclip_ids = os.path.join(tmp, "skirt_unclipped_ids.png")
    run_bim(bim, [
        "render", proj,
        "--eye", "18.0,-18.0,2.2",
        "--target", "0.0,0.0,0.1",
        "--size", "640x360",
        "--out", unclip_png,
        "--ids", unclip_ids,
        "--style", "realistic",
        "--quality", "presentation",
        "--sun", "135,45",
    ])
    w, h, urgb = decode_rgb_png(unclip_png)
    _, _, uids = decode_rgb_png(unclip_ids)

    # Count dark soil-brown skirt pixels anywhere in the unclipped render.
    soil_unclipped = 0
    for y in range(h):
        for x in range(w):
            i = (y * w + x) * 3
            r, g, b = urgb[i], urgb[i + 1], urgb[i + 2]
            if r > g + 12 and g > b + 6 and 25 <= r <= 155 and b <= 95:
                soil_unclipped += 1
    if soil_unclipped > 25:
        fail(f"visible dark soil skirt pixels in unclipped horizon render: {soil_unclipped}")

    # Corner outer pixel must have ID 0 (clipped beyond horizon fade disk).
    def id_px(img: bytes, px: int, py: int) -> int:
        i = (py * w + px) * 3
        return img[i] | (img[i + 1] << 8) | (img[i + 2] << 16)

    if id_px(uids, 4, h - 4) != 0 or id_px(uids, w - 4, h - 4) != 0:
        fail("outer bottom corners of unclipped Site horizon render still carry non-zero entity IDs")

    # 2. Section-box cutaway slicing right through the Site earth solid -> crisp soil cap pixels MUST appear!
    cut_png = os.path.join(tmp, "skirt_cut.png")
    run_bim(bim, [
        "render", proj,
        "--eye", "15.0,-15.0,3.2",
        "--target", "0.0,0.0,-0.6",
        "--section-box", "-10.0,-6.0,-3.0,6.0,10.0,4.0",
        "--size", "640x360",
        "--out", cut_png,
        "--style", "realistic",
        "--quality", "presentation",
        "--sun", "135,45",
    ])
    w, h, crgb = decode_rgb_png(cut_png)
    soil_cut = 0
    for y in range(h):
        for x in range(w):
            i = (y * w + x) * 3
            r, g, b = crgb[i], crgb[i + 1], crgb[i + 2]
            if r > g + 10 and g > b + 5 and 30 <= r <= 170 and b <= 105:
                soil_cut += 1
    if soil_cut < 500:
        fail(f"expected crisp soil cut cap pixels inside --section-box, found only {soil_cut}")
    print(f"  [ok] Site horizon skirt clip/fade: unclipped soil={soil_unclipped}, section-box soil={soil_cut}")


def check_datetime_solar_shadows(bim: str, tmp: str) -> None:
    proj = os.path.join(tmp, "solar")
    run_bim(bim, ["init", proj])
    ops = [
        {"op": "create", "id": "L0", "kind": "Level", "props": {"name": "L0", "elevation": 0.0}},
        {"op": "create", "id": "L1", "kind": "Level", "props": {"name": "L1", "elevation": 7.0}},
        {
            "op": "create", "id": "SITE", "kind": "Site",
            "props": {
                "name": "London",
                "ground_elevation": 0.0,
                "latitude": 51.5074,
                "longitude": -0.1278,
                "true_north_angle": 0.0,
                "earth_depth": 1.0,
                "terrain_vertices": [-25.0, -25.0, 0.0, 25.0, -25.0, 0.0, 25.0, 25.0, 0.0, -25.0, 25.0, 0.0],
                "terrain_triangles": [0, 1, 2, 0, 2, 3],
            },
        },
        {"op": "create", "id": "M_WHT", "kind": "Material", "props": {"name": "White", "base_color": [0.85, 0.85, 0.82, 1.0], "roughness": 0.9}},
        {"op": "create", "id": "M_TWR", "kind": "Material", "props": {"name": "Tower", "base_color": [0.65, 0.65, 0.68, 1.0], "roughness": 0.8}},
        {"op": "create", "id": "PAD", "kind": "Slab", "props": {"level": {"ref": "L0"}, "thickness": 0.1, "material": {"ref": "M_WHT"}, "boundary": [-10.0, -10.0, 10.0, -10.0, 10.0, 10.0, -10.0, 10.0]}},
        {"op": "create", "id": "TOWER", "kind": "Column", "props": {"base": {"ref": "L0"}, "top": {"ref": "L1"}, "x": 0.0, "y": 0.0, "section_b": 1.6, "section_h": 1.6, "material": {"ref": "M_TWR"}}},
    ]
    apply_ops(bim, proj, ops)

    # Error handling: exit 2 on malformed ISO-8601 and mutually exclusive --sun + --datetime.
    for bad in ("not-a-date", "2026-02-29T12:00:00Z", "2026-06-21T12:00:00"):
        run_bim(bim, [
            "render", proj, "--eye", "0,-0.5,24", "--target", "0,0,0",
            "--size", "64x64", "--out", os.path.join(tmp, "bad.png"), "--datetime", bad,
        ], expect_code=2)
    run_bim(bim, [
        "render", proj, "--eye", "0,-0.5,24", "--target", "0,0,0",
        "--size", "64x64", "--out", os.path.join(tmp, "bad2.png"),
        "--sun", "35,45", "--datetime", "2026-06-21T12:00:00Z",
    ], expect_code=2)

    am_png = os.path.join(tmp, "solar_am.png")
    pm_png = os.path.join(tmp, "solar_pm.png")
    for ts, path in (("2026-06-21T07:00:00Z", am_png), ("2026-06-21T17:00:00Z", pm_png)):
        run_bim(bim, [
            "render", proj,
            "--eye", "0.0,-0.4,24.0",
            "--target", "0.0,0.0,0.0",
            "--ortho", "22.0",
            "--size", "320x320",
            "--out", path,
            "--datetime", ts,
            "--style", "realistic",
            "--quality", "presentation",
            "--no-ssao",
        ])

    def side_stats(path: str) -> tuple[float, float, int, int]:
        w, h, rgb = decode_rgb_png(path)
        west = [lum(rgb, w, x, y) for y in range(40, 290) for x in range(30, 145)]
        east = [lum(rgb, w, x, y) for y in range(40, 290) for x in range(175, 290)]
        w_shadow = sum(1 for v in west if v < 212.0)
        e_shadow = sum(1 for v in east if v < 212.0)
        return sum(west) / len(west), sum(east) / len(east), w_shadow, e_shadow

    am_w, am_e, am_ws, am_es = side_stats(am_png)
    pm_w, pm_e, pm_ws, pm_es = side_stats(pm_png)
    if am_ws < 1000 or am_ws <= am_es * 5 or am_w >= am_e - 2.0:
        fail(f"morning shadow should fall West: west_mean={am_w:.1f} east_mean={am_e:.1f} west_px={am_ws} east_px={am_es}")
    if pm_es < 1000 or pm_es <= pm_ws * 5 or pm_e >= pm_w - 2.0:
        fail(f"afternoon shadow should fall East: west_mean={pm_w:.1f} east_mean={pm_e:.1f} west_px={pm_ws} east_px={pm_es}")
    print(f"  [ok] --datetime solar shadow shift: AM west={am_ws}px ({am_w:.1f}) vs east={am_es}px ({am_e:.1f}); PM east={pm_es}px ({pm_e:.1f}) vs west={pm_ws}px ({pm_w:.1f})")


def main() -> None:
    if len(sys.argv) != 4:
        fail("usage: check.py <bim> <repo_root> <cargo_target_dir>")
    bim, root, target_dir = sys.argv[1], sys.argv[2], sys.argv[3]
    check_shaders_and_source(root, target_dir)
    with tempfile.TemporaryDirectory(prefix="judge-t231-") as tmp:
        check_oblique_moire(bim, tmp)
        check_horizon_skirt(bim, tmp)
        check_datetime_solar_shadows(bim, tmp)


if __name__ == "__main__":
    main()
