"""T18.1 oracle: native wgpu triplanar procedural PBR textures, ACES tone mapping,
indirect bounce lighting, luminaire fills & radial terrain horizon fade.
Usage: python -I check.py <bim>
"""
import atexit
import os
import shutil
import sys
import tempfile

import numpy as np
from PIL import Image

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import Bim, create, ref, ops_doc  # noqa: E402

BIM = sys.argv[1]
TMP = tempfile.mkdtemp(prefix="judge-t181-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def read_png(path):
    return np.array(Image.open(path).convert("RGB"), dtype=np.float32)


def lum(rgb):
    return rgb[..., 0] * 0.2126 + rgb[..., 1] * 0.7152 + rgb[..., 2] * 0.0722


def color_dist(a, b):
    return float(np.linalg.norm(np.asarray(a, dtype=np.float32) - np.asarray(b, dtype=np.float32)))


def main():
    b = Bim(BIM)

    def render(d, eye, target, size, extra, name):
        out = os.path.join(TMP, name)
        w, h = size
        b.run([
            "render", d,
            "--eye", f"{eye[0]},{eye[1]},{eye[2]}",
            "--target", f"{target[0]},{target[1]},{target[2]}",
            "--size", f"{w}x{h}",
            "--out", out,
            *extra,
        ])
        if not os.path.exists(out):
            fail(f"bim render did not produce {out}")
        img = read_png(out)
        if img.shape != (h, w, 3):
            fail(f"{name} has shape {img.shape}, expected ({h}, {w}, 3)")
        return img

    def pick_id(d, eye, target, size, px, py, extra=()):
        w, h = size
        out = os.path.join(TMP, "pick_tmp.png")
        res = b.run([
            "render", d,
            "--eye", f"{eye[0]},{eye[1]},{eye[2]}",
            "--target", f"{target[0]},{target[1]},{target[2]}",
            "--size", f"{w}x{h}",
            "--out", out,
            "--pick", f"{px},{py}",
            *extra,
        ])
        return res.stdout.strip()

    # ------------------------------------------------- 1. All 7 procedural textures + Clay/Technical disable
    # Arrange 7 distinct walls side-by-side along x facing -y so ortho view frames all cleanly.
    specs = [
        # (name, x_center, material_props, min_real_std)
        ("brick",    -9.0, {"name": "facing_brick", "base_color": "#a84632", "roughness": 0.85, "texture": "brick", "texture_scale": 0.85}, 8.0),
        ("slate",    -6.0, {"name": "roof_slate",   "base_color": "#45505e", "roughness": 0.65, "texture": "slate", "texture_scale": 0.90}, 5.0),
        ("wood",     -3.0, {"name": "oak_timber",   "base_color": "#8f623d", "roughness": 0.58, "texture": "wood",  "texture_scale": 1.20}, 5.0),
        ("concrete",  0.0, {"name": "cast_conc",    "base_color": "#8c9196", "roughness": 0.85, "texture": "concrete", "texture_scale": 2.00}, 2.5),
        ("plaster",   3.0, {"name": "skim_plaster", "base_color": "#e8e3d9", "roughness": 0.90, "texture": "plaster", "texture_scale": 1.50}, 0.7),
        ("grass",     6.0, {"name": "lawn_turf",    "base_color": "#4e7a34", "roughness": 0.95, "texture": "grass", "texture_scale": 2.50}, 5.0),
        ("tile",      9.0, {"name": "ceramic_tile", "base_color": "#b86b4a", "roughness": 0.45, "texture": "tile",  "texture_scale": 0.60}, 6.0),
    ]
    ops = [create("L0", "Level", {"elevation": 0.0})]
    for name, xc, mprops, _ in specs:
        mid = f"M_{name}"
        wtid = f"WT_{name}"
        wid = f"W_{name}"
        ops.append(create(mid, "Material", mprops))
        ops.append(create(wtid, "WallType", {"layer_thickness": [0.25], "layer_material": [ref(mid)]}))
        ops.append(create(wid, "Wall", {
            "level": ref("L0"), "x1": xc - 1.15, "y1": 0.0, "x2": xc + 1.15, "y2": 0.0,
            "height": 3.0, "type": ref(wtid),
        }))
    d_mat = b.project("materials")
    b.apply(d_mat, ops_doc(*ops))

    # Ortho height = 4.8 and width = 840, height = 192 -> aspect 4.375 -> x spans [-10.5, +10.5].
    sz = (840, 192)
    eye_m, tgt_m = (0.0, -8.0, 1.5), (0.0, 0.0, 1.5)
    # Sun shines directly onto the -y faces (azimuth 180 deg = -y).
    common_cam = ["--ortho", "4.8", "--sun", "155,32", "--no-ssao"]
    img_real = render(d_mat, eye_m, tgt_m, sz, ["--style", "realistic", "--quality", "presentation", *common_cam], "tex_real.png")
    img_real_2 = render(d_mat, eye_m, tgt_m, sz, ["--style", "realistic", "--quality", "presentation", *common_cam], "tex_real_2.png")
    img_clay = render(d_mat, eye_m, tgt_m, sz, ["--style", "clay", "--quality", "presentation", *common_cam], "tex_clay.png")
    img_tech = render(d_mat, eye_m, tgt_m, sz, ["--style", "technical", "--quality", "presentation", *common_cam], "tex_tech.png")

    # Deterministic repeatability check.
    if not np.array_equal(img_real, img_real_2):
        fail("procedural PBR rendering is not byte-for-byte deterministic across runs")

    w, h = sz
    for name, xc, _, min_std in specs:
        px_c = int(round(((xc + 10.5) / 21.0) * w))
        py_c = h // 2
        # Confirm ID picking resolves the exact panel wall.
        picked = pick_id(d_mat, eye_m, tgt_m, sz, px_c, py_c, common_cam)
        if picked != f"W_{name}":
            fail(f"ID pick on {name} panel at ({px_c},{py_c}) returned '{picked}', want 'W_{name}'")
        patch_r = img_real[py_c - 32 : py_c + 32, px_c - 32 : px_c + 32]
        patch_c = img_clay[py_c - 32 : py_c + 32, px_c - 32 : px_c + 32]
        patch_t = img_tech[py_c - 32 : py_c + 32, px_c - 32 : px_c + 32]
        std_r = float(lum(patch_r).std())
        std_c = float(lum(patch_c).std())
        std_t = float(lum(patch_t).std())
        if std_r < min_std:
            fail(f"Realistic {name} texture luminance std {std_r:.2f} < expected {min_std:.2f}")
        if std_c > 0.8:
            fail(f"Clay style leaked texture onto {name}: luminance std {std_c:.2f} > 0.8")
        if std_t > 0.8:
            fail(f"Technical style leaked texture onto {name}: luminance std {std_t:.2f} > 0.8")

    # Sanity-check color fidelity (brick red-dominant, grass green-dominant).
    def panel_mean(img, xc):
        px_c = int(round(((xc + 10.5) / 21.0) * w))
        return img[h // 2 - 28 : h // 2 + 28, px_c - 28 : px_c + 28].mean(axis=(0, 1))

    c_brick = panel_mean(img_real, -9.0)
    c_grass = panel_mean(img_real, 6.0)
    if not (c_brick[0] > c_brick[1] and c_brick[0] > c_brick[2]):
        fail(f"brick mean RGB {c_brick} is not red-dominant")
    if not (c_grass[1] > c_grass[0] and c_grass[1] > c_grass[2]):
        fail(f"grass mean RGB {c_grass} is not green-dominant")

    # ------------------------------------------------- 2. texture_scale end-to-end + auto-inference (no texture prop)
    d_scale_a = b.project("scale_a")
    b.apply(d_scale_a, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        # Intentionally omit "texture" so MaterialDef infers brick from name/hatch_pattern!
        create("M_BRICK", "Material", {"name": "heritage brick", "base_color": "#a84632", "roughness": 0.85, "hatch_pattern": "brick", "texture_scale": 0.45}),
        create("WT", "WallType", {"layer_thickness": [0.25], "layer_material": [ref("M_BRICK")]}),
        create("W", "Wall", {"level": ref("L0"), "x1": -2.0, "y1": 0.0, "x2": 2.0, "y2": 0.0, "height": 3.0, "type": ref("WT")}),
    ))
    d_scale_b = b.project("scale_b")
    b.apply(d_scale_b, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        create("M_BRICK", "Material", {"name": "heritage brick", "base_color": "#a84632", "roughness": 0.85, "hatch_pattern": "brick", "texture_scale": 1.80}),
        create("WT", "WallType", {"layer_thickness": [0.25], "layer_material": [ref("M_BRICK")]}),
        create("W", "Wall", {"level": ref("L0"), "x1": -2.0, "y1": 0.0, "x2": 2.0, "y2": 0.0, "height": 3.0, "type": ref("WT")}),
    ))
    img_sa = render(d_scale_a, (0.0, -5.0, 1.5), (0.0, 0.0, 1.5), (256, 192), ["--ortho", "2.6", "--sun", "170,25", "--no-ssao"], "scale_a.png")
    img_sb = render(d_scale_b, (0.0, -5.0, 1.5), (0.0, 0.0, 1.5), (256, 192), ["--ortho", "2.6", "--sun", "170,25", "--no-ssao"], "scale_b.png")
    if float(lum(img_sa).std()) < 8.0:
        fail(f"auto-inferred brick texture failed to activate (std={float(lum(img_sa).std()):.2f})")
    scale_diff = float(np.abs(img_sa - img_sb).mean())
    if scale_diff < 4.0:
        fail(f"texture_scale 0.45 vs 1.80 produced nearly identical images (mean diff {scale_diff:.2f})")

    # ------------------------------------------------- 3. ACES Filmic highlight roll-off on sunlit white plaster
    d_plaster = b.project("sunlit_plaster")
    b.apply(d_plaster, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        create("M_WHITE", "Material", {"name": "white_plaster", "base_color": "#ffffff", "roughness": 0.90, "texture": "plaster"}),
        create("WT", "WallType", {"layer_thickness": [0.25], "layer_material": [ref("M_WHITE")]}),
        create("W", "Wall", {"level": ref("L0"), "x1": -3.0, "y1": 0.0, "x2": 3.0, "y2": 0.0, "height": 3.0, "type": ref("WT")}),
    ))
    img_wp = render(d_plaster, (0.0, -5.0, 1.5), (0.0, 0.0, 1.5), (256, 192), ["--ortho", "2.4", "--sun", "180,15", "--no-ssao"], "sunlit_plaster.png")
    wp_patch = img_wp[32:160, 48:208]
    wp_mean = float(lum(wp_patch).mean())
    wp_max = float(wp_patch.max())
    clipped_frac = float(((wp_patch[..., 0] >= 255) & (wp_patch[..., 1] >= 255) & (wp_patch[..., 2] >= 255)).mean())
    if wp_mean < 185.0:
        fail(f"sunlit white plaster is too dark (mean lum {wp_mean:.1f} < 185.0)")
    if wp_max >= 253.0 or clipped_frac > 0.0:
        fail(f"ACES highlight roll-off clipped sunlit white plaster (max={wp_max:.0f}, clipped={clipped_frac:.4f})")

    # ------------------------------------------------- 4. Interior indirect bounce & luminaire fill (presentation tier)
    room_ops = [
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("M_INT", "Material", {"name": "grey_plaster", "base_color": "#7a7874", "roughness": 0.90, "texture": "plaster"}),
        create("WT_I", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M_INT")]}),
        create("FLR", "Slab", {"level": ref("L0"), "boundary": [0, 0, 5, 0, 5, 5, 0, 5], "thickness": 0.2, "material": ref("M_INT")}),
        create("CEIL", "Slab", {"level": ref("L1"), "boundary": [0, 0, 5, 0, 5, 5, 0, 5], "thickness": 0.2, "material": ref("M_INT")}),
        create("WS", "Wall", {"level": ref("L0"), "x1": 0, "y1": 0, "x2": 5, "y2": 0, "height": 3.0, "type": ref("WT_I")}),
        create("WE", "Wall", {"level": ref("L0"), "x1": 5, "y1": 0, "x2": 5, "y2": 5, "height": 3.0, "type": ref("WT_I")}),
        create("WN", "Wall", {"level": ref("L0"), "x1": 5, "y1": 5, "x2": 0, "y2": 5, "height": 3.0, "type": ref("WT_I")}),
        create("WW", "Wall", {"level": ref("L0"), "x1": 0, "y1": 5, "x2": 0, "y2": 0, "height": 3.0, "type": ref("WT_I")}),
    ]
    d_dark = b.project("interior_dark")
    b.apply(d_dark, ops_doc(*room_ops))

    d_lit = b.project("interior_lit")
    lum_ops = list(room_ops) + [
        create("P_LUM", "Product", {
            "catalog": "test", "catalog_version": "1", "sku": "lum-1",
            "category": "lighting", "name": "Ceiling Luminaire",
            "geometry_template": "luminaire", "size": [0.4, 0.4, 0.2],
        }),
        create("F_LUM", "Furniture", {
            "level": ref("L0"), "x": 1.6, "y": 1.6, "angle": 0.0,
            "product": ref("P_LUM"), "z_offset": 2.4,
        }),
    ]
    b.apply(d_lit, ops_doc(*lum_ops))

    eye_i, tgt_i, sz_i = (4.0, 4.0, 1.3), (0.3, 0.3, 1.2), (256, 192)
    img_dark_p = render(d_dark, eye_i, tgt_i, sz_i, ["--quality", "presentation", "--sun", "40,55"], "int_dark_p.png")
    img_lit_p = render(d_lit, eye_i, tgt_i, sz_i, ["--quality", "presentation", "--sun", "40,55"], "int_lit_p.png")
    img_dark_i = render(d_dark, eye_i, tgt_i, sz_i, ["--quality", "interactive", "--sun", "40,55"], "int_dark_i.png")
    img_lit_i = render(d_lit, eye_i, tgt_i, sz_i, ["--quality", "interactive", "--sun", "40,55"], "int_lit_i.png")

    corner_dark = img_dark_p[40:150, 48:208]
    corner_lit = img_lit_p[40:150, 48:208]
    l_dark = float(lum(corner_dark).mean())
    p10_dark = float(np.percentile(lum(corner_dark), 10))
    l_lit = float(lum(corner_lit).mean())
    warm_dark = float((corner_dark[..., 0] - corner_dark[..., 2]).mean())
    warm_lit = float((corner_lit[..., 0] - corner_lit[..., 2]).mean())
    if l_dark < 30.0 or p10_dark < 18.0:
        fail(f"enclosed interior shadow is too dark (mean={l_dark:.1f}, p10={p10_dark:.1f})")
    if l_lit <= l_dark + 8.0:
        fail(f"luminaire fill did not lift presentation interior (dark={l_dark:.1f}, lit={l_lit:.1f})")
    if warm_lit <= warm_dark + 4.0:
        fail(f"luminaire fill did not add subtle warmth (R-B dark={warm_dark:.2f}, lit={warm_lit:.2f})")
    # Interactive tier skips luminaire fills.
    inter_diff = float(np.abs(img_lit_i[40:150, 48:208] - img_dark_i[40:150, 48:208]).mean())
    if inter_diff > 1.5:
        fail(f"interactive tier unexpectedly applied luminaire fill (mean diff {inter_diff:.2f})")

    # ------------------------------------------------- 5. Radial terrain horizon fade on Site
    d_site = b.project("site_fade")
    b.apply(d_site, ops_doc(
        create("M_GRASS", "Material", {"name": "lawn", "base_color": "#4f7d32", "roughness": 0.95, "texture": "grass", "texture_scale": 2.5}),
        create("SITE_1", "Site", {
            "name": "Fade Plot",
            "ground_elevation": 0.0,
            "earth_depth": 0.0,
            "terrain_vertices": [-25.0, -25.0, 0.0, 25.0, -25.0, 0.0, 25.0, 25.0, 0.0, -25.0, 25.0, 0.0],
            "terrain_triangles": [0, 1, 2, 0, 2, 3],
            "material": ref("M_GRASS"),
        }),
    ))
    site_out = os.path.join(TMP, "site.png")
    site_ids_out = os.path.join(TMP, "site_ids.png")
    sz_s = (320, 240)
    b.run([
        "render", d_site,
        "--eye", "0,-12,3.0", "--target", "0,22,0.5",
        "--size", f"{sz_s[0]}x{sz_s[1]}",
        "--out", site_out, "--ids", site_ids_out,
        "--no-ssao", "--sun", "140,40",
    ])
    site_img = read_png(site_out)
    site_ids = read_png(site_ids_out)
    # Find centre column boundary between Site (nonzero id) and sky (zero id).
    col_id = site_ids[:, sz_s[0] // 2].sum(axis=-1)
    fg_rows = np.where(col_id > 0.5)[0]
    if len(fg_rows) < 30:
        fail("Site terrain did not cover enough vertical rows in horizon fade test")
    horizon_row = int(fg_rows[0])
    if horizon_row < 6 or fg_rows[-1] - horizon_row < 30:
        fail(f"Site horizon row {horizon_row} poorly framed (rows {fg_rows[0]}..{fg_rows[-1]})")
    sky_px = site_img[horizon_row - 4 : horizon_row - 1, sz_s[0] // 2 - 12 : sz_s[0] // 2 + 12].mean(axis=(0, 1))
    far_px = site_img[horizon_row + 1 : horizon_row + 3, sz_s[0] // 2 - 12 : sz_s[0] // 2 + 12].mean(axis=(0, 1))
    near_px = site_img[sz_s[1] - 18 : sz_s[1] - 6, sz_s[0] // 2 - 16 : sz_s[0] // 2 + 16].mean(axis=(0, 1))
    d_far = color_dist(far_px, sky_px)
    d_near = color_dist(near_px, sky_px)
    if d_near < 30.0:
        fail(f"near grass {near_px} indistinguishable from sky horizon {sky_px}")
    if d_far >= d_near * 0.45:
        fail(f"Site far edge {far_px} did not fade toward sky {sky_px} (far dist={d_far:.1f}, near dist={d_near:.1f})")

    print(
        f"  [ok] 7 triplanar textures verified (brick std={lum(img_real[h//2-32:h//2+32, int(round(((-9+10.5)/21)*w))-32:int(round(((-9+10.5)/21)*w))+32]).std():.1f}), "
        f"Clay/Tech flat, scale diff={scale_diff:.1f}, plaster mean={wp_mean:.1f} max={wp_max:.0f}, "
        f"interior lum {l_dark:.1f}->{l_lit:.1f} (warmth {warm_dark:.1f}->{warm_lit:.1f}), "
        f"horizon fade dist {d_near:.1f}->{d_far:.1f}"
    )


if __name__ == "__main__":
    main()
