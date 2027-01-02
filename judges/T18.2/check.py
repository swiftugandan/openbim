"""T18.2 oracle: material-faithful & lazy per-layer WallLayer(i) section-box caps.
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
TMP = tempfile.mkdtemp(prefix="judge-t182-")
atexit.register(shutil.rmtree, TMP, True)


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def read_png(path):
    return np.array(Image.open(path).convert("RGB"), dtype=np.float32)


def color_dist(a, b):
    return float(np.linalg.norm(np.asarray(a, dtype=np.float32) - np.asarray(b, dtype=np.float32)))


def hex_to_srgb(h):
    h = h.lstrip("#")
    return np.array([int(h[i : i + 2], 16) / 255.0 for i in (0, 2, 4)], dtype=np.float32)


def main():
    b = Bim(BIM)

    def render(d, eye, target, size, extra, name, ids_name=None):
        out = os.path.join(TMP, name)
        args = [
            "render", d,
            "--eye", f"{eye[0]},{eye[1]},{eye[2]}",
            "--target", f"{target[0]},{target[1]},{target[2]}",
            "--size", f"{size[0]}x{size[1]}",
            "--out", out,
        ]
        ids_path = None
        if ids_name is not None:
            ids_path = os.path.join(TMP, ids_name)
            args.extend(["--ids", ids_path])
        args.extend(extra)
        b.run(args)
        img = read_png(out)
        if img.shape != (size[1], size[0], 3):
            fail(f"{name} has shape {img.shape}, expected ({size[1]}, {size[0]}, 3)")
        if ids_path is not None:
            return img, read_png(ids_path)
        return img

    def world_to_px_yz(y, z, y_center, z_center, ortho_h, w, h):
        # Camera looks along +x with up=+z, so screen right is -y and screen up is +z.
        ortho_w = ortho_h * (w / h)
        px = int(round((0.5 - (y - y_center) / ortho_w) * w))
        py = int(round((0.5 - (z - z_center) / ortho_h) * h))
        return px, py

    def patch_stats(img, ids, px, py, rx=5, ry=5):
        p = img[py - ry : py + ry + 1, px - rx : px + rx + 1]
        pid = ids[py - ry : py + ry + 1, px - rx : px + rx + 1]
        return p.mean(axis=(0, 1)), float(p.std(axis=(0, 1)).max()), float(pid.max())

    # ------------------------------------------------- 1. Material-faithful caps across neutral & explicit cut_color solids
    d_mats = b.project("mats_cap")
    b.apply(d_mats, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 1.4}),
        create("L2", "Level", {"elevation": 2.2}),
        create("M_CONC", "Material", {"name": "concrete", "base_color": "#80807d", "roughness": 0.85, "texture": "concrete"}),
        create("M_GYP", "Material", {"name": "gypsum_board", "base_color": "#e6e2dc", "roughness": 0.90, "texture": "plaster"}),
        create("M_STEEL", "Material", {"name": "structural_steel", "base_color": "#383e45", "roughness": 0.30, "metallic": 0.9}),
        create("M_EXP", "Material", {"name": "explicit_cut", "base_color": "#777777", "cut_color": "#1a66cc", "roughness": 0.8}),
        create("WT_GYP", "WallType", {"layer_thickness": [0.6], "layer_material": [ref("M_GYP")]}),
        create("P_WC", "Product", {
            "catalog": "test", "catalog_version": "1", "sku": "wc-cap",
            "category": "sanitary", "name": "Porcelain WC",
            "geometry_template": "wc", "size": [1.0, 1.2, 1.4],
        }),
        # All solids cross x = 0.0 and are spaced cleanly along y in [-3.4, +3.6].
        create("S_CONC", "Slab", {
            "level": ref("L1"), "boundary": [-1.0, 2.2, 2.0, 2.2, 2.0, 3.6, -1.0, 3.6],
            "thickness": 0.8, "material": ref("M_CONC"),
        }),
        create("F_WC", "Furniture", {
            "level": ref("L0"), "x": 0.0, "y": 1.0, "angle": 0.0, "product": ref("P_WC"),
        }),
        create("C_STEEL", "Column", {
            "x": 0.0, "y": -0.35, "base": ref("L0"), "top": ref("L2"),
            "section_b": 1.0, "section_h": 0.8, "material": ref("M_STEEL"),
        }),
        create("W_GYP", "Wall", {
            "level": ref("L0"), "x1": -1.0, "y1": -1.55, "x2": 2.0, "y2": -1.55,
            "height": 2.2, "type": ref("WT_GYP"),
        }),
        create("C_EXP", "Column", {
            "x": 0.0, "y": -2.85, "base": ref("L0"), "top": ref("L2"),
            "section_b": 1.0, "section_h": 0.8, "material": ref("M_EXP"),
        }),
    ))

    sz = (640, 320)
    ortho_h = 4.0
    eye, tgt = (-6.0, 0.0, 1.0), (0.0, 0.0, 1.0)
    img_cap, ids_cap = render(
        d_mats, eye, tgt, sz,
        ["--ortho", str(ortho_h), "--section-box", "0,-5,-1,6,5,5", "--style", "realistic", "--quality", "presentation"],
        "mats_cap.png", "mats_cap_ids.png",
    )

    samples = [
        ("concrete_slab", 2.9, 1.0, True),
        ("porcelain_wc", 1.0, 0.62, True),
        ("steel_col", -0.35, 1.0, True),
        ("gypsum_wall", -1.55, 1.0, True),
        ("explicit_cut", -2.85, 1.0, False),
    ]
    colors = {}
    for name, wy, wz, is_neutral in samples:
        px, py = world_to_px_yz(wy, wz, 0.0, 1.0, ortho_h, sz[0], sz[1])
        mean, std, max_id = patch_stats(img_cap, ids_cap, px, py, rx=6, ry=4)
        if max_id > 0.5:
            fail(f"{name} cap at ({px},{py}) leaked nonzero picking ID {max_id} (broken opaque stencil mask)")
        if std > 1.2:
            fail(f"{name} cap at ({px},{py}) is not flat unlit (std={std:.2f}, rgb={mean})")
        if is_neutral:
            spread = float(mean.max() - mean.min())
            rb = float(mean[0] - mean[2])
            if spread > 12.0 or rb > 12.0:
                fail(f"neutral {name} cap has forced terracotta/chromatic tint: rgb={mean} (spread={spread:.1f}, R-B={rb:.1f})")
        colors[name] = mean

    # Verify distinct cap RGB clusters across neutral materials (concrete, porcelain, steel, gypsum).
    if color_dist(colors["concrete_slab"], colors["porcelain_wc"]) < 25.0:
        fail(f"concrete slab {colors['concrete_slab']} and porcelain WC {colors['porcelain_wc']} caps are too close")
    if color_dist(colors["concrete_slab"], colors["steel_col"]) < 20.0:
        fail(f"concrete slab {colors['concrete_slab']} and steel col {colors['steel_col']} caps are too close")
    if color_dist(colors["gypsum_wall"], colors["steel_col"]) < 40.0:
        fail(f"gypsum wall {colors['gypsum_wall']} and steel col {colors['steel_col']} caps are too close")
    # Porcelain must be lighter than concrete, concrete lighter than dark steel.
    if not (colors["porcelain_wc"].mean() > colors["concrete_slab"].mean() + 25.0 > colors["steel_col"].mean() + 45.0):
        fail(f"unexpected neutral luminance order: porcelain={colors['porcelain_wc']}, concrete={colors['concrete_slab']}, steel={colors['steel_col']}")

    # Verify explicit Material.cut_color (#1a66cc) was honored directly.
    exp_want = hex_to_srgb("#1a66cc") * 255.0
    if color_dist(colors["explicit_cut"], exp_want) > 4.0:
        fail(f"explicit cut_color mismatch: got {colors['explicit_cut']}, want {exp_want}")

    # Verify picking & rendering without --section-box remain intact.
    pick_res = b.run([
        "render", d_mats, "--eye", "-6.0,-0.35,1.0", "--target", "0.0,-0.35,1.0",
        "--size", "256x192", "--pick", "128,96", "--out", os.path.join(TMP, "pick_col.png"),
    ])
    if pick_res.stdout.strip() != "C_STEEL":
        fail(f"unclipped pick aimed at C_STEEL returned '{pick_res.stdout.strip()}', want 'C_STEEL'")

    # ------------------------------------------------- 2. Lazy per-layer WallLayer(i) cross-section stripes
    d_cav = b.project("cavity_wall")
    b.apply(d_cav, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        create("M_BRICK", "Material", {"name": "facing_brick", "base_color": "#a84632", "roughness": 0.85, "texture": "brick"}),
        create("M_INSUL", "Material", {"name": "pir_insulation", "base_color": "#e0b840", "roughness": 0.90, "hatch_pattern": "insulation"}),
        create("M_BLOCK", "Material", {"name": "dense_block", "base_color": "#7d8286", "roughness": 0.88, "texture": "concrete"}),
        create("M_PLAST", "Material", {"name": "gypsum_plaster", "base_color": "#ece8df", "roughness": 0.90, "texture": "plaster"}),
        create("WT_CAV", "WallType", {
            "layer_thickness": [0.102, 0.100, 0.100, 0.040],
            "layer_material": [ref("M_BRICK"), ref("M_INSUL"), ref("M_BLOCK"), ref("M_PLAST")],
            "layer_role": ["cladding", "insulation", "core", "finish_int"],
        }),
        create("W_CAV", "Wall", {
            "level": ref("L0"), "x1": -1.0, "y1": 0.0, "x2": 3.0, "y2": 0.0,
            "height": 2.4, "type": ref("WT_CAV"),
        }),
    ))

    cw_sz = (480, 240)
    cw_ortho = 0.6
    # Total thickness = 0.342 m -> half = 0.171 m.
    # Layers ordered left-to-right looking +x (so +y first, -y last):
    #   brick:      [+0.069, +0.171] -> center +0.120
    #   insulation: [-0.031, +0.069] -> center +0.019
    #   blockwork:  [-0.131, -0.031] -> center -0.081
    #   plaster:    [-0.171, -0.131] -> center -0.151
    cav_img, cav_ids = render(
        d_cav, (-2.0, 0.0, 1.2), (1.0, 0.0, 1.2), cw_sz,
        ["--ortho", str(cw_ortho), "--section-box", "1.0,-1.0,-0.5,4.0,1.0,3.0", "--style", "realistic", "--quality", "presentation"],
        "cavity_cap.png", "cavity_cap_ids.png",
    )

    layer_centers = [
        ("brick", 0.120),
        ("insulation", 0.019),
        ("blockwork", -0.081),
        ("plaster", -0.151),
    ]
    lcols = {}
    for lname, ly in layer_centers:
        px, py = world_to_px_yz(ly, 1.2, 0.0, 1.2, cw_ortho, cw_sz[0], cw_sz[1])
        mean, std, max_id = patch_stats(cav_img, cav_ids, px, py, rx=3, ry=16)
        if max_id > 0.5:
            fail(f"cavity wall {lname} stripe leaked nonzero ID {max_id}")
        if std > 1.2:
            fail(f"cavity wall {lname} stripe is not flat unlit (std={std:.2f})")
        lcols[lname] = mean

    names = [k for k, _ in layer_centers]
    for i in range(len(names)):
        for j in range(i + 1, len(names)):
            d_ij = color_dist(lcols[names[i]], lcols[names[j]])
            if d_ij < 25.0:
                fail(f"cavity wall layers {names[i]} {lcols[names[i]]} and {names[j]} {lcols[names[j]]} are not distinct (dist={d_ij:.1f})")

    if not (lcols["brick"][0] > lcols["brick"][1] * 1.5 and lcols["brick"][0] > lcols["brick"][2] * 1.8):
        fail(f"brick layer cap is not deep terracotta: {lcols['brick']}")
    if not (lcols["insulation"][0] > lcols["insulation"][2] * 1.6 and lcols["insulation"][1] > lcols["insulation"][2] * 1.3):
        fail(f"insulation layer cap is not warm yellow-ochre: {lcols['insulation']}")
    if float(lcols["blockwork"].max() - lcols["blockwork"].min()) > 12.0:
        fail(f"blockwork layer cap gained forced tint: {lcols['blockwork']}")
    if float(lcols["plaster"].max() - lcols["plaster"].min()) > 16.0:
        fail(f"plaster layer cap gained forced tint: {lcols['plaster']}")
    if lcols["plaster"].mean() <= lcols["blockwork"].mean() + 35.0:
        fail(f"plaster layer {lcols['plaster']} should be clearly lighter than blockwork {lcols['blockwork']}")

    # Confirm unclipped exterior pick & brick PBR color on W_CAV without --section-box.
    unclip_out = os.path.join(TMP, "cav_unclip.png")
    pick_cav = b.run([
        "render", d_cav, "--eye", "1.0,5.0,1.2", "--target", "1.0,0.0,1.2",
        "--size", "256x192", "--pick", "128,96", "--out", unclip_out,
    ])
    if pick_cav.stdout.strip() != "W_CAV":
        fail(f"unclipped pick on W_CAV returned '{pick_cav.stdout.strip()}', want 'W_CAV'")
    unclip_c = read_png(unclip_out)[96 - 16 : 96 + 16, 128 - 16 : 128 + 16].mean(axis=(0, 1))
    if not (unclip_c[0] > unclip_c[1] and unclip_c[0] > unclip_c[2]):
        fail(f"unclipped W_CAV exterior brick skin lost red dominance: {unclip_c}")

    # Clay & Technical section styles retain flat architectural cut tones.
    cav_clay, _ = render(
        d_cav, (-2.0, 0.0, 1.2), (1.0, 0.0, 1.2), cw_sz,
        ["--ortho", str(cw_ortho), "--section-box", "1.0,-1.0,-0.5,4.0,1.0,3.0", "--style", "clay"],
        "cavity_clay.png", "cavity_clay_ids.png",
    )
    cav_tech, _ = render(
        d_cav, (-2.0, 0.0, 1.2), (1.0, 0.0, 1.2), cw_sz,
        ["--ortho", str(cw_ortho), "--section-box", "1.0,-1.0,-0.5,4.0,1.0,3.0", "--style", "technical"],
        "cavity_tech.png", "cavity_tech_ids.png",
    )
    clay_mid = cav_clay[cw_sz[1] // 2, cw_sz[0] // 2]
    tech_mid = cav_tech[cw_sz[1] // 2, cw_sz[0] // 2]
    if color_dist(clay_mid, np.array([0.50, 0.46, 0.42]) * 255.0) > 4.0:
        fail(f"clay cap color drifted: {clay_mid}")
    if color_dist(tech_mid, np.array([0.22, 0.25, 0.30]) * 255.0) > 4.0:
        fail(f"technical cap color drifted: {tech_mid}")

    # ------------------------------------------------- 3. Site solid earth cap (when closed skirt is compiled)
    d_site = b.project("site_earth")
    b.apply(d_site, ops_doc(
        create("M_GRASS", "Material", {"name": "lawn_grass", "base_color": "#4f7d32", "roughness": 0.95, "texture": "grass"}),
        create("SITE_1", "Site", {
            "name": "Cut Plot",
            "ground_elevation": 0.0,
            "earth_depth": 1.5,
            "terrain_vertices": [-4.0, -4.0, 0.0, 4.0, -4.0, 0.0, 4.0, 4.0, 0.0, -4.0, 4.0, 0.0],
            "terrain_triangles": [0, 1, 2, 0, 2, 3],
            "material": ref("M_GRASS"),
        }),
    ))
    site_img, site_ids = render(
        d_site, (-8.0, 0.0, -0.7), (0.0, 0.0, -0.7), (256, 160),
        ["--ortho", "2.4", "--section-box", "0,-5,-3,5,5,2", "--style", "realistic"],
        "site_cap.png", "site_cap_ids.png",
    )
    site_center_id = int(site_ids[80, 128].max())
    site_note = "open surface (earth skirt pending)"
    if site_center_id == 0:
        sc = site_img[74:86, 120:136].mean(axis=(0, 1))
        # Distinguish closed earth cap from sky gradient: sky is bright blue-grey (B > R).
        if sc[2] < sc[0]:
            if not (sc[0] > sc[1] and sc[1] > sc[2]):
                fail(f"Site solid skirt cap is not earth-brown soil: {sc}")
            site_note = f"earth cap rgb={np.round(sc, 1)}"

    print(
        f"  [ok] neutral caps (conc={np.round(colors['concrete_slab'], 0)}, "
        f"porc={np.round(colors['porcelain_wc'], 0)}, steel={np.round(colors['steel_col'], 0)}, "
        f"gyp={np.round(colors['gypsum_wall'], 0)}), explicit={np.round(colors['explicit_cut'], 0)}, "
        f"cavity layers distinct (brick={np.round(lcols['brick'], 0)}, insul={np.round(lcols['insulation'], 0)}, "
        f"block={np.round(lcols['blockwork'], 0)}, plast={np.round(lcols['plaster'], 0)}), site={site_note}"
    )


if __name__ == "__main__":
    main()
