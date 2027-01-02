"""T18.3 parity oracle: compares Playwright WebGL2/WebGPU renders against native `bim render` stills.
Checks ACES Filmic + linear->sRGB colorimetry, sky dome gradient, triplanar procedural PBR variance
vs flat Clay/Technical, radial Site terrain horizon fade, neutral section caps, and ~100 ms
progressive soft shadow refinement.
Usage: python -I compare.py <tmp-dir>
"""
import json
import os
import sys

import numpy as np
from PIL import Image

TMP = sys.argv[1]


def fail(msg):
    print(f"JUDGE FAIL: {msg}", file=sys.stderr)
    sys.exit(1)


def read_png(name):
    p = os.path.join(TMP, name)
    if not os.path.exists(p):
        fail(f"missing rendered image {p}")
    return np.array(Image.open(p).convert("RGB"), dtype=np.float32)


def lum(rgb):
    return rgb[..., 0] * 0.2126 + rgb[..., 1] * 0.7152 + rgb[..., 2] * 0.0722


def color_dist(a, b):
    return float(np.linalg.norm(np.asarray(a, dtype=np.float32) - np.asarray(b, dtype=np.float32)))


def project(pt, eye, target, fov_deg, w, h):
    eye = np.asarray(eye, dtype=np.float64)
    target = np.asarray(target, dtype=np.float64)
    f = target - eye
    f /= np.linalg.norm(f)
    r = np.cross(f, [0.0, 0.0, 1.0])
    r /= np.linalg.norm(r)
    u = np.cross(r, f)
    d = np.asarray(pt, dtype=np.float64) - eye
    zc = np.dot(d, f)
    t = np.tan(np.deg2rad(fov_deg) * 0.5)
    aspect = w / h
    px = int(round(w * 0.5 + (np.dot(d, r) / zc / (t * aspect)) * w * 0.5))
    py = int(round(h * 0.5 - (np.dot(d, u) / zc / t) * h * 0.5))
    return px, py


def main():
    meta = json.load(open(os.path.join(TMP, "meta.json")))

    # 1. Colorimetry parity: WebGL2 vs native wgpu (brick, grass, sunlit white plaster)
    nat = read_png("colorimetry_native.png")
    web = read_png("colorimetry_web.png")
    if nat.shape != web.shape:
        fail(f"colorimetry shape mismatch: native {nat.shape} vs web {web.shape}")
    h, w, _ = nat.shape
    eye, tgt, fov = [0.0, -9.0, 1.5], [0.0, 0.0, 1.5], 45.0
    for label, xc in [("brick", -3.2), ("grass", 0.0), ("white_plaster", 3.2)]:
        px, py = project([xc, -0.125, 1.5], eye, tgt, fov, w, h)
        p_nat = nat[py - 18 : py + 18, px - 18 : px + 18]
        p_web = web[py - 18 : py + 18, px - 18 : px + 18]
        m_nat = p_nat.mean(axis=(0, 1))
        m_web = p_web.mean(axis=(0, 1))
        diff = float(np.abs(m_nat - m_web).mean())
        ldiff = abs(float(lum(m_nat) - lum(m_web)))
        if diff > 18.0 or ldiff > 15.0:
            fail(f"colorimetry mismatch on {label}: native={m_nat.round(1)} web={m_web.round(1)} (mean_diff={diff:.1f}, lum_diff={ldiff:.1f})")
        if label == "brick":
            if not (m_web[0] > m_web[1] and m_web[0] > m_web[2]) or float(lum(m_web)) < 60.0:
                fail(f"WebGL2 brick looks dark maroon or desaturated: RGB={m_web.round(1)}, lum={lum(m_web):.1f}")
        if label == "grass":
            if not (m_web[1] > m_web[0] and m_web[1] > m_web[2]) or m_web[1] < 80.0:
                fail(f"WebGL2 grass looks crushed/swampy: RGB={m_web.round(1)}")
        if label == "white_plaster":
            wp_lum = float(lum(p_web).mean())
            wp_max = float(p_web.max())
            if wp_lum < 180.0 or wp_max >= 254.0:
                fail(f"WebGL2 ACES highlight roll-off invalid on white plaster: lum={wp_lum:.1f}, max={wp_max:.0f}")

    # Optional WebGPU vs WebGL2 parity
    gpu_diff_msg = "n/a"
    if meta.get("hasGpu"):
        wgpu_img = read_png("colorimetry_webgpu.png")
        gpu_diff = float(np.abs(wgpu_img - web).mean())
        if gpu_diff > 10.0:
            fail(f"WebGPU vs WebGL2 colorimetry diverged: mean abs diff {gpu_diff:.2f} > 10.0")
        gpu_diff_msg = f"{gpu_diff:.2f}"

    # 2. Sky dome gradient (zenith vs horizon) + parity with native sky
    sky_n = read_png("sky_native.png")
    sky_w = read_png("sky_web.png")
    sh, sw, _ = sky_w.shape
    zen_w = sky_w[10:26, sw // 2 - 20 : sw // 2 + 20].mean(axis=(0, 1))
    hor_w = sky_w[sh - 26 : sh - 10, sw // 2 - 20 : sw // 2 + 20].mean(axis=(0, 1))
    zen_n = sky_n[10:26, sw // 2 - 20 : sw // 2 + 20].mean(axis=(0, 1))
    hor_n = sky_n[sh - 26 : sh - 10, sw // 2 - 20 : sw // 2 + 20].mean(axis=(0, 1))
    if float(lum(hor_w) - lum(zen_w)) < 20.0:
        fail(f"WebGL2 sky dome lacks vertical gradient: zenith={zen_w.round(1)}, horizon={hor_w.round(1)}")
    if zen_w[2] <= zen_w[0] + 15.0:
        fail(f"WebGL2 zenith sky is not cool blue: RGB={zen_w.round(1)}")
    if color_dist(zen_w, zen_n) > 8.0 or color_dist(hor_w, hor_n) > 8.0:
        fail(f"WebGL2 sky gradient differs from native: web=({zen_w.round(1)}, {hor_w.round(1)}) nat=({zen_n.round(1)}, {hor_n.round(1)})")

    # 3. Triplanar procedural PBR textures: variance in Realistic, flat in Clay & Technical
    tr = read_png("tex_real.png")
    tc = read_png("tex_clay.png")
    tt = read_png("tex_tech.png")
    th, tw, _ = tr.shape
    tex_specs = [
        ("brick",    -9.0, 6.0),
        ("slate",    -6.0, 4.0),
        ("wood",     -3.0, 4.0),
        ("concrete",  0.0, 2.0),
        ("plaster",   3.0, 0.5),
        ("grass",     6.0, 4.0),
        ("tile",      9.0, 5.0),
    ]
    t_eye, t_tgt, t_fov = [0.0, -18.5, 1.5], [0.0, 0.0, 1.5], 20.0
    brick_std = 0.0
    for name, xc, min_std in tex_specs:
        px, py = project([xc, -0.125, 1.5], t_eye, t_tgt, t_fov, tw, th)
        pr = tr[max(0, py - 24) : min(th, py + 24), max(0, px - 24) : min(tw, px + 24)]
        pc = tc[max(0, py - 24) : min(th, py + 24), max(0, px - 24) : min(tw, px + 24)]
        pt = tt[max(0, py - 24) : min(th, py + 24), max(0, px - 24) : min(tw, px + 24)]
        sr = float(lum(pr).std())
        sc = float(lum(pc).std())
        st = float(lum(pt).std())
        if name == "brick":
            brick_std = sr
        if sr < min_std:
            fail(f"WebGL2 Realistic {name} luminance std {sr:.2f} < {min_std:.2f}")
        if sc > 1.2:
            fail(f"WebGL2 Clay leaked texture onto {name}: luminance std {sc:.2f} > 1.2")
        if st > 1.2:
            fail(f"WebGL2 Technical leaked texture onto {name}: luminance std {st:.2f} > 1.2")

    # 4. Radial Site terrain horizon fade (compared against native sky horizon)
    site_n = read_png("site_native.png")
    site_w = read_png("site_web.png")
    sih, siw, _ = site_w.shape
    cx = siw // 2
    # At eye=[0,-12,3], target=[0,22,0.5], fov=45, find row where Site transitions to sky.
    sky_top_px = site_w[8:14, cx - 12 : cx + 12].mean(axis=(0, 1))
    # Scan downward for first row matching green grass or strongly deviating from sky gradient near horizon.
    # Project far edge (0, 25, 0) and near ground (0, -2, 0).
    _, y_far = project([0.0, 25.0, 0.0], [0.0, -12.0, 3.0], [0.0, 22.0, 0.5], 45.0, siw, sih)
    _, y_near = project([0.0, -2.0, 0.0], [0.0, -12.0, 3.0], [0.0, 22.0, 0.5], 45.0, siw, sih)
    sky_hor_px = site_w[max(0, y_far - 5) : max(1, y_far - 2), cx - 12 : cx + 12].mean(axis=(0, 1))
    far_px = site_w[min(sih - 2, y_far + 1) : min(sih - 1, y_far + 3), cx - 12 : cx + 12].mean(axis=(0, 1))
    near_y = min(sih - 10, max(y_near, sih - 20))
    near_px = site_w[near_y - 6 : near_y + 6, cx - 16 : cx + 16].mean(axis=(0, 1))
    d_near = color_dist(near_px, sky_hor_px)
    d_far = color_dist(far_px, sky_hor_px)
    if d_near < 30.0:
        fail(f"WebGL2 near grass {near_px.round(1)} indistinguishable from sky {sky_hor_px.round(1)}")
    if d_far >= d_near * 0.45:
        fail(f"WebGL2 Site far edge {far_px.round(1)} did not fade toward sky {sky_hor_px.round(1)} (far={d_far:.1f}, near={d_near:.1f})")
    site_mean_diff = float(np.abs(site_w - site_n).mean())
    if site_mean_diff > 18.0:
        fail(f"WebGL2 Site render diverged from native: mean diff {site_mean_diff:.1f}")

    # 5. Progressive soft shadow pass settling (~100 ms after setCamera)
    sh_early = read_png("shadow_early.png")
    sh_late = read_png("shadow_settled.png")
    l_early = lum(sh_early)
    l_late = lum(sh_late)
    shadow_delta = l_early - l_late  # positive where shadow darkened the floor
    darkened_pixels = int((shadow_delta > 15.0).sum())
    if darkened_pixels < 150:
        fail(f"progressive soft shadow did not settle after 100 ms (darkened_pixels={darkened_pixels}, max_delta={float(shadow_delta.max()):.1f})")

    # 6. Neutral section-box cap (no forced terracotta)
    cap_img = read_png("cap_web.png")
    ch, cw, _ = cap_img.shape
    cap_px = cap_img[ch // 2 - 10 : ch // 2 + 10, cw // 2 - 10 : cw // 2 + 10].mean(axis=(0, 1))
    if abs(float(cap_px[0] - cap_px[2])) >= 25.0:
        fail(f"section-box cap appears tinted/terracotta instead of neutral grey: RGB={cap_px.round(1)}")

    print(
        f"  [ok] WebGL2/native colorimetry matched (brick std={brick_std:.1f}, webgpu diff={gpu_diff_msg}), "
        f"sky gradient ok, horizon fade {d_near:.1f}->{d_far:.1f}, "
        f"shadow settled ({darkened_pixels} px darkened), cap RGB={cap_px.round(0).astype(int).tolist()}"
    )


if __name__ == "__main__":
    main()
