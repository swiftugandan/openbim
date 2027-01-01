"""T10.2 oracle: native wgpu two-tier PBR renderer & CLI flags. Usage: python -I check.py <bim>"""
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
TMP = tempfile.mkdtemp(prefix="judge-t102-")
atexit.register(shutil.rmtree, TMP, True)

W, H = 320, 240


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def read_png(path):
    return np.array(Image.open(path).convert("RGB"), dtype=np.float32)


def lum(rgb):
    return rgb[..., 0] * 0.2126 + rgb[..., 1] * 0.7152 + rgb[..., 2] * 0.0722


def color_dist(a, b):
    return float(np.linalg.norm(np.asarray(a, dtype=np.float32) - np.asarray(b, dtype=np.float32)))


def saturation(rgb):
    mx = rgb.max(axis=-1)
    mn = rgb.min(axis=-1)
    return np.where(mx > 1e-3, (mx - mn) / np.maximum(mx, 1e-3), 0.0)


def main():
    b = Bim(BIM)

    def render(d, eye, target, extra, name):
        out = os.path.join(TMP, name)
        b.run([
            "render", d,
            "--eye", f"{eye[0]},{eye[1]},{eye[2]}",
            "--target", f"{target[0]},{target[1]},{target[2]}",
            "--size", f"{W}x{H}",
            "--out", out,
            *extra,
        ])
        if not os.path.exists(out):
            fail(f"bim render did not produce {out}")
        img = read_png(out)
        if img.shape != (H, W, 3):
            fail(f"{name} has shape {img.shape}, expected ({H}, {W}, 3)")
        return img

    def pick_rgb_region(img, cx, cy, r=6):
        y0, y1 = max(0, cy - r), min(H, cy + r)
        x0, x1 = max(0, cx - r), min(W, cx + r)
        return img[y0:y1, x0:x1].mean(axis=(0, 1))

    # ------------------------------------------------------------------ 1. PBR materials + clay + technical
    d_mat = b.project("mat")
    b.apply(d_mat, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        create("L1", "Level", {"elevation": 3.0}),
        create("M_RED", "Material", {"name": "brick", "base_color": "#cc3322", "roughness": 0.85}),
        create("M_BLU", "Material", {"name": "blue_steel", "base_color": "#2255cc", "roughness": 0.3, "metallic": 0.8}),
        create("M_GRN", "Material", {"name": "green_conc", "base_color": "#33aa44", "roughness": 0.9}),
        create("WT_RED", "WallType", {"layer_thickness": [0.25], "layer_material": [ref("M_RED")]}),
        create("WT_GRN", "WallType", {"layer_thickness": [0.25], "layer_material": [ref("M_GRN")]}),
        create("W_LEFT", "Wall", {"level": ref("L0"), "x1": -4.0, "y1": 0.0, "x2": -1.0, "y2": 0.0, "height": 3.0, "type": ref("WT_RED")}),
        create("W_RIGHT", "Wall", {"level": ref("L0"), "x1": 1.0, "y1": 0.0, "x2": 4.0, "y2": 0.0, "height": 3.0, "type": ref("WT_GRN")}),
        create("COL", "Column", {"x": 0.0, "y": 0.0, "base": ref("L0"), "top": ref("L1"), "section_b": 0.8, "section_h": 0.8, "material": ref("M_BLU")}),
    ))

    eye_m, tgt_m = (0.0, -10.0, 1.5), (0.0, 0.0, 1.5)
    img_real = render(d_mat, eye_m, tgt_m, ["--quality", "presentation", "--style", "realistic", "--sun", "30,45"], "mat_real.png")
    img_clay = render(d_mat, eye_m, tgt_m, ["--quality", "presentation", "--style", "clay", "--sun", "30,45"], "mat_clay.png")
    img_tech = render(d_mat, eye_m, tgt_m, ["--quality", "presentation", "--style", "technical", "--sun", "30,45"], "mat_tech.png")
    img_inter = render(d_mat, eye_m, tgt_m, ["--quality", "interactive", "--style", "realistic", "--sun", "30,45"], "mat_inter.png")

    # Left wall (red), centre column (blue), right wall (green)
    c_red = pick_rgb_region(img_real, W // 4, H // 2)
    c_blu = pick_rgb_region(img_real, W // 2, H // 2)
    c_grn = pick_rgb_region(img_real, 3 * W // 4, H // 2)
    if color_dist(c_red, c_grn) < 35.0:
        fail(f"realistic: red brick wall {c_red} and green wall {c_grn} are not distinct")
    if color_dist(c_red, c_blu) < 35.0 or color_dist(c_grn, c_blu) < 35.0:
        fail(f"realistic: blue column {c_blu} not distinct from walls {c_red}, {c_grn}")
    if c_red[0] <= c_red[1] or c_red[0] <= c_red[2]:
        fail(f"realistic: red brick wall pixel {c_red} is not red-dominant")
    if c_grn[1] <= c_grn[0] or c_grn[1] <= c_grn[2]:
        fail(f"realistic: green wall pixel {c_grn} is not green-dominant")

    # Clay must be low saturation / uniform hue vs realistic
    sat_real = saturation(np.stack([c_red, c_blu, c_grn])).mean()
    clay_red = pick_rgb_region(img_clay, W // 4, H // 2)
    clay_blu = pick_rgb_region(img_clay, W // 2, H // 2)
    clay_grn = pick_rgb_region(img_clay, 3 * W // 4, H // 2)
    sat_clay = saturation(np.stack([clay_red, clay_blu, clay_grn])).mean()
    if color_dist(clay_red, clay_grn) > color_dist(c_red, c_grn) * 0.45:
        fail(f"clay style did not unify colors: real dist={color_dist(c_red, c_grn):.1f}, clay dist={color_dist(clay_red, clay_grn):.1f}")
    if sat_clay >= sat_real * 0.6:
        fail(f"clay saturation {sat_clay:.3f} should be much lower than realistic {sat_real:.3f}")

    # Technical style: strong edge contrast vs smooth clay
    if np.abs(img_tech - img_clay).mean() < 2.0:
        fail("technical style output is nearly identical to clay style")
    dx = np.abs(np.diff(lum(img_tech), axis=1))
    dy = np.abs(np.diff(lum(img_tech), axis=0))
    if dx.max() < 40.0 and dy.max() < 40.0:
        fail("technical style lacks crisp edge contrast")

    # Interactive vs presentation differ
    if np.abs(img_inter - img_real).mean() < 0.1:
        fail("interactive and presentation renders are identical")

    # ------------------------------------------------------------------ 2. Glass transparency
    d_glass = b.project("glass")
    b.apply(d_glass, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        create("M_WALL", "Material", {"name": "grey", "base_color": "#888888", "roughness": 0.8}),
        create("M_FRM", "Material", {"name": "frame", "base_color": "#222222", "roughness": 0.4}),
        create("M_GLS", "Material", {"name": "glass", "base_color": "#cce8ff", "roughness": 0.05, "transmission": 0.88}),
        create("M_BACK", "Material", {"name": "magenta", "base_color": "#ff00aa", "roughness": 0.8}),
        create("WT_W", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M_WALL")]}),
        create("WT_B", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("M_BACK")]}),
        create("WF", "Wall", {"level": ref("L0"), "x1": -4.0, "y1": 0.0, "x2": 4.0, "y2": 0.0, "height": 3.0, "type": ref("WT_W")}),
        create("WIN", "Opening", {
            "host": ref("WF"), "kind": "window", "offset": 3.0, "sill": 0.8, "width": 2.0, "height": 1.4,
            "frame_width": 0.06, "frame_depth": 0.1, "mullions_x": 0, "mullions_y": 0,
            "frame_material": ref("M_FRM"), "glass_material": ref("M_GLS"),
        }),
        create("WB", "Wall", {"level": ref("L0"), "x1": -4.0, "y1": 3.0, "x2": 4.0, "y2": 3.0, "height": 3.0, "type": ref("WT_B")}),
    ))
    img_g = render(d_glass, (0.0, -6.0, 1.5), (0.0, 0.0, 1.5), ["--quality", "presentation", "--style", "realistic"], "glass.png")
    c_pane = pick_rgb_region(img_g, W // 2, H // 2, r=8)
    c_ext = pick_rgb_region(img_g, W // 6, H // 2, r=8)
    if color_dist(c_pane, c_ext) < 25.0:
        fail(f"glass pane {c_pane} looks identical to opaque grey exterior wall {c_ext}; interior magenta wall not visible")

    # ------------------------------------------------------------------ 3. Shadow darkening
    d_sh = b.project("shadow")
    b.apply(d_sh, ops_doc(
        create("L0", "Level", {"elevation": 0.0}),
        create("M_SLB", "Material", {"name": "slab", "base_color": "#dddddd", "roughness": 0.9}),
        create("M_OCC", "Material", {"name": "occluder", "base_color": "#777777", "roughness": 0.8}),
        create("WT_O", "WallType", {"layer_thickness": [0.3], "layer_material": [ref("M_OCC")]}),
        create("S0", "Slab", {"level": ref("L0"), "boundary": [-8, -8, 8, -8, 8, 8, -8, 8], "thickness": 0.2, "material": ref("M_SLB")}),
        create("OCC", "Wall", {"level": ref("L0"), "x1": -1.5, "y1": 0.0, "x2": 1.5, "y2": 0.0, "height": 3.0, "type": ref("WT_O")}),
    ))
    # Sun from +y throws shadow toward -y; sun from -y throws shadow toward +y.
    img_s1 = render(d_sh, (0.0, -7.0, 5.0), (0.0, -1.5, 0.0), ["--quality", "presentation", "--style", "realistic", "--sun", "0,35"], "sun_n.png")
    img_s2 = render(d_sh, (0.0, -7.0, 5.0), (0.0, -1.5, 0.0), ["--quality", "presentation", "--style", "realistic", "--sun", "180,35"], "sun_s.png")
    l1 = lum(img_s1[H // 3 : 2 * H // 3, W // 3 : 2 * W // 3]).mean()
    l2 = lum(img_s2[H // 3 : 2 * H // 3, W // 3 : 2 * W // 3]).mean()
    if abs(l1 - l2) < 5.0:
        fail(f"shadow darkening not detected between opposing sun azimuths (lum={l1:.1f} vs {l2:.1f})")

    # ------------------------------------------------------------------ 4. --ortho vs --fov
    img_fov = render(d_mat, (0.0, -10.0, 1.5), (0.0, 0.0, 1.5), ["--fov", "60"], "fov.png")
    img_ortho = render(d_mat, (0.0, -10.0, 1.5), (0.0, 0.0, 1.5), ["--ortho", "6.0"], "ortho.png")
    if np.abs(img_fov - img_ortho).mean() < 5.0:
        fail("--ortho projection is nearly identical to --fov 60")

    # ------------------------------------------------------------------ 5. --hide-kinds & --discipline
    img_full = render(d_mat, eye_m, tgt_m, ["--style", "realistic"], "full.png")
    img_hide = render(d_mat, eye_m, tgt_m, ["--style", "realistic", "--hide-kinds", "Column"], "hide_col.png")
    if color_dist(pick_rgb_region(img_full, W // 2, H // 2), pick_rgb_region(img_hide, W // 2, H // 2)) < 25.0:
        fail("--hide-kinds Column did not remove the blue column at the image centre")

    img_arch = render(d_mat, eye_m, tgt_m, ["--style", "realistic", "--discipline", "arch"], "disc_arch.png")
    if color_dist(pick_rgb_region(img_full, W // 2, H // 2), pick_rgb_region(img_arch, W // 2, H // 2)) < 25.0:
        fail("--discipline arch did not filter out the structural Column")

    # ------------------------------------------------------------------ 6. Section-box per-material caps
    img_sec = render(d_mat, (0.0, -8.0, 4.5), (0.0, 0.0, 1.0),
                     ["--style", "realistic", "--section-box", "-5,-2,0,5,2,1.5"], "secbox.png")
    sec_left = pick_rgb_region(img_sec, W // 4, H // 2)
    sec_right = pick_rgb_region(img_sec, 3 * W // 4, H // 2)
    if color_dist(sec_left, sec_right) < 25.0:
        fail(f"section-box cap tints across red/green walls are not distinct ({sec_left} vs {sec_right})")

    print("T10.2 judge: all checks passed")


if __name__ == "__main__":
    main()
