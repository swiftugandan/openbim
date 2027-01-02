#!/usr/bin/env python3
"""Automated semantic visual invariant oracles for OpenBIM rendered PNGs and SVG sheets.

Reusable by T23.2 and T30.1.

Checks:
  1. slab_stripes     - No exposed horizontal slab edge stripes across exterior wall cladding.
  2. floating_pipes   - No floating vertical downpipes failing to reach terrain/patio surface.
  3. svg_overlaps     - No overlapping SVG labels, tables, North arrows, or callout badges.
  4. oblique_moire    - High-frequency aliasing (moiré) energy stays below threshold.
  5. skirt_corners    - Unclipped horizon renders have no hard earth skirt corners;
                        section-box renders preserve a sharp soil cut edge.

Usage:
  .oracles/py/bin/python -I -B judges/visual_oracles.py --self-test
  .oracles/py/bin/python -I -B judges/visual_oracles.py --image render.png [--section-box]
  .oracles/py/bin/python -I -B judges/visual_oracles.py --svg sheet.svg
"""

from __future__ import annotations

import argparse
import json
import math
import re
import sys
import xml.etree.ElementTree as ET
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image, ImageDraw


@dataclass
class OracleResult:
    name: str
    passed: bool
    metric: float
    threshold: float
    message: str


def _load_rgb_float(image: Image.Image | str | Path) -> np.ndarray:
    if isinstance(image, (str, Path)):
        img = Image.open(image).convert("RGB")
    else:
        img = image.convert("RGB")
    return np.asarray(img, dtype=np.float32) / 255.0


def _luminance(rgb: np.ndarray) -> np.ndarray:
    return 0.2126 * rgb[..., 0] + 0.7152 * rgb[..., 1] + 0.0722 * rgb[..., 2]


def check_no_exposed_slab_stripes(
    image: Image.Image | str | Path,
    delta_threshold: float = 0.16,
    min_width_frac: float = 0.55,
    max_band_height_frac: float = 0.06,
) -> OracleResult:
    """Detect thin horizontal band mismatches cutting across exterior wall facades."""
    rgb = _load_rgb_float(image)
    h, w, _ = rgb.shape
    lum = _luminance(rgb)

    # Identify candidate horizontal rows that look like a uniform thin stripe
    # strongly contrasting with both the rows directly above and below.
    margin_y = max(4, int(h * 0.12))
    x0 = max(2, int(w * 0.15))
    x1 = min(w - 2, int(w * 0.85))
    band_region_rgb = rgb[:, x0:x1, :]
    band_region_lum = lum[:, x0:x1]
    span_w = max(1, x1 - x0)

    max_band_h = max(3, int(h * max_band_height_frac))
    min_run = max(4, int(span_w * min_width_frac))

    worst_score = 0.0
    worst_info = "no exposed horizontal slab stripes detected"

    row_std = band_region_lum.std(axis=1)
    # Skip flat sky/background rows completely by comparing against vertical neighborhood
    for band_h in range(2, min(max_band_h, max(3, h - 2 * margin_y)) + 1):
        pad = max(4, band_h)
        for y in range(margin_y, h - margin_y - band_h):
            above_lo = max(0, y - pad)
            above_hi = y
            below_lo = y + band_h
            below_hi = min(h, y + band_h + pad)
            if above_hi <= above_lo or below_hi <= below_lo:
                continue

            center_rgb = band_region_rgb[y : y + band_h].mean(axis=0)  # (W, 3)
            above_rgb = np.median(band_region_rgb[above_lo:above_hi], axis=0)
            below_rgb = np.median(band_region_rgb[below_lo:below_hi], axis=0)

            # Above and below must belong to a similar cladding surface
            side_diff = np.linalg.norm(above_rgb - below_rgb, axis=1)
            diff_above = np.linalg.norm(center_rgb - above_rgb, axis=1)
            diff_below = np.linalg.norm(center_rgb - below_rgb, axis=1)

            # Stripe pixels: both neighbors agree, center sharply differs from both
            stripe_mask = (
                (side_diff < 0.14)
                & (diff_above > delta_threshold)
                & (diff_below > delta_threshold)
                & (np.minimum(diff_above, diff_below) > delta_threshold)
            )
            # Measure longest contiguous horizontal stripe segment
            if int(stripe_mask.sum()) < min_run:
                continue

            best_run = 0
            cur_run = 0
            for val in stripe_mask:
                if val:
                    cur_run += 1
                    if cur_run > best_run:
                        best_run = cur_run
                else:
                    cur_run = 0

            if best_run >= min_run:
                # Confirm the band itself is fairly uniform vertically & horizontally
                score = float(np.median(np.minimum(diff_above[stripe_mask], diff_below[stripe_mask])))
                if score > worst_score and float(row_std[y : y + band_h].mean()) < 0.28:
                    worst_score = score
                    worst_info = (
                        f"exposed horizontal stripe at y={y}..{y + band_h} "
                        f"({best_run}/{span_w} px wide, color delta={score:.3f})"
                    )

    passed = worst_score <= delta_threshold
    return OracleResult(
        name="slab_stripes",
        passed=passed,
        metric=round(worst_score, 4),
        threshold=delta_threshold,
        message=worst_info if not passed else "OK: no exposed exterior slab stripes",
    )


def check_no_floating_downpipes(
    image: Image.Image | str | Path,
    min_height_frac: float = 0.14,
    ground_delta_threshold: float = 0.14,
    max_pipe_width_px: int = 16,
) -> OracleResult:
    """Detect slender vertical pipes terminating in mid-air above a wall/background gap."""
    rgb = _load_rgb_float(image)
    h, w, _ = rgb.shape

    min_h = max(18, int(h * min_height_frac))
    # Estimate dominant bottom ground colour from the lower 10% band
    ground_band = rgb[int(h * 0.88) : h, :, :].reshape(-1, 3)
    ground_med = np.median(ground_band, axis=0)

    # Identify narrow vertical strips that strongly differ from immediate left/right facade pixels
    inner_off = max(6, max_pipe_width_px // 2 + 1)
    outer_off = inner_off + 5
    col_mask = np.zeros((h, w), dtype=bool)
    for x in range(outer_off, w - outer_off):
        left_ref = np.median(rgb[:, x - outer_off : x - inner_off, :], axis=1)
        right_ref = np.median(rgb[:, x + inner_off : x + outer_off, :], axis=1)
        bg_agree = np.linalg.norm(left_ref - right_ref, axis=1) < 0.14
        diff_l = np.linalg.norm(rgb[:, x, :] - left_ref, axis=1)
        diff_r = np.linalg.norm(rgb[:, x, :] - right_ref, axis=1)
        col_mask[:, x] = bg_agree & (np.minimum(diff_l, diff_r) > 0.18)

    # Group adjacent active columns into candidate vertical pipe runs
    active_cols = np.where(col_mask.sum(axis=0) >= min_h)[0]
    clusters: list[tuple[int, int]] = []
    for x in active_cols:
        if not clusters or x > clusters[-1][1] + 2:
            clusters.append((int(x), int(x)))
        else:
            clusters[-1] = (clusters[-1][0], int(x))

    floating_gap = 0.0
    worst_msg = "OK: no floating downpipes detected"

    for cx0, cx1 in clusters:
        cw = cx1 - cx0 + 1
        if cw > max_pipe_width_px:
            continue
        strip_active = col_mask[:, cx0 : cx1 + 1].any(axis=1)
        ys = np.where(strip_active)[0]
        if ys.size == 0:
            continue
        # Find longest contiguous vertical run
        best_y0, best_y1 = int(ys[0]), int(ys[0])
        cur_y0, cur_y1 = int(ys[0]), int(ys[0])
        for y in ys[1:]:
            yi = int(y)
            if yi <= cur_y1 + 2:
                cur_y1 = yi
            else:
                if (cur_y1 - cur_y0) > (best_y1 - best_y0):
                    best_y0, best_y1 = cur_y0, cur_y1
                cur_y0, cur_y1 = yi, yi
        if (cur_y1 - cur_y0) > (best_y1 - best_y0):
            best_y0, best_y1 = cur_y0, cur_y1

        if (best_y1 - best_y0 + 1) < min_h:
            continue

        # Check what is directly below the bottom tip of this vertical pipe
        tip_y = best_y1
        if tip_y >= h - 4:
            continue
        below_lo = min(h - 1, tip_y + 2)
        below_hi = min(h, tip_y + max(8, int(h * 0.04)))
        side_lo = max(0, cx0 - 8)
        side_hi = min(w, cx1 + 9)
        below_rgb = np.median(rgb[below_lo:below_hi, cx0 : cx1 + 1, :], axis=(0, 1))
        # Compare below-tip colour to side wall colour just above the tip
        above_band = rgb[max(0, tip_y - 10) : max(1, tip_y - 1), side_lo:side_hi, :]
        # Exclude the pipe columns themselves
        mask_side = np.ones(side_hi - side_lo, dtype=bool)
        mask_side[(cx0 - side_lo) : (cx1 + 1 - side_lo)] = False
        if not mask_side.any():
            continue
        wall_rgb = np.median(above_band[:, mask_side, :], axis=(0, 1))

        dist_to_wall = float(np.linalg.norm(below_rgb - wall_rgb))
        dist_to_ground = float(np.linalg.norm(below_rgb - ground_med))

        # If below the pipe is still identical to the wall behind it (not terrain/patio/drain),
        # the pipe terminates in mid-air above the ground!
        if dist_to_wall < ground_delta_threshold and dist_to_ground > ground_delta_threshold:
            gap_frac = float(h - tip_y) / float(h)
            if gap_frac > floating_gap:
                floating_gap = gap_frac
                worst_msg = (
                    f"floating downpipe at x={cx0}..{cx1}, y={best_y0}..{tip_y} "
                    f"(below matches wall d={dist_to_wall:.3f}, ground d={dist_to_ground:.3f})"
                )

    passed = floating_gap == 0.0
    return OracleResult(
        name="floating_pipes",
        passed=passed,
        metric=round(floating_gap, 4),
        threshold=0.0,
        message=worst_msg,
    )


def _parse_translate(transform: str) -> tuple[float, float, float]:
    tx, ty, rot_deg = 0.0, 0.0, 0.0
    if not transform:
        return tx, ty, rot_deg
    m_tr = re.search(r"translate\(\s*([+-]?[\d.eE+-]+)(?:[\s,]+([+-]?[\d.eE+-]+))?\s*\)", transform)
    if m_tr:
        tx = float(m_tr.group(1))
        ty = float(m_tr.group(2) or 0.0)
    m_rot = re.search(r"rotate\(\s*([+-]?[\d.eE+-]+)", transform)
    if m_rot:
        rot_deg = float(m_rot.group(1))
    return tx, ty, rot_deg


def _parse_float_attr(elem: ET.Element, key: str, default: float = 0.0) -> float:
    raw = elem.attrib.get(key)
    if raw is None:
        return default
    m = re.match(r"^\s*([+-]?[\d.eE+-]+)", raw)
    return float(m.group(1)) if m else default


def _boxes_overlap(
    a: tuple[float, float, float, float],
    b: tuple[float, float, float, float],
    pad: float = 1.0,
) -> float:
    ix0 = max(a[0] + pad, b[0] + pad)
    iy0 = max(a[1] + pad, b[1] + pad)
    ix1 = min(a[2] - pad, b[2] - pad)
    iy1 = min(a[3] - pad, b[3] - pad)
    if ix1 <= ix0 or iy1 <= iy0:
        return 0.0
    return (ix1 - ix0) * (iy1 - iy0)


def check_no_svg_overlaps(
    svg_source: str | Path,
    min_overlap_area: float = 4.0,
) -> OracleResult:
    """Detect overlapping SVG text labels, tables, North arrows, and callout badges."""
    if isinstance(svg_source, Path) or (
        isinstance(svg_source, str) and not svg_source.lstrip().startswith("<")
    ):
        svg_text = Path(svg_source).read_text(encoding="utf-8")
    else:
        svg_text = svg_source

    root = ET.fromstring(svg_text)

    items: list[tuple[str, str, tuple[float, float, float, float], str]] = []
    # (role, label, (x0, y0, x1, y1), signature)

    def walk(node: ET.Element, ox: float, oy: float, parent_role: str) -> None:
        tag = node.tag.split("}")[-1]
        tx, ty, rot_deg = _parse_translate(node.attrib.get("transform", ""))
        cx, cy = ox + tx, oy + ty
        role = (
            node.attrib.get("data-role")
            or node.attrib.get("class")
            or node.attrib.get("id")
            or parent_role
        )
        role_l = role.lower()

        if tag == "text":
            txt = "".join(node.itertext()).strip()
            if txt:
                x = _parse_float_attr(node, "x", 0.0)
                y = _parse_float_attr(node, "y", 0.0)
                fs = _parse_float_attr(node, "font-size", 10.0)
                style = node.attrib.get("style", "")
                m_fs = re.search(r"font-size\s*:\s*([+-]?[\d.]+)", style)
                if m_fs:
                    fs = float(m_fs.group(1))
                w_est = max(fs * 0.55, len(txt) * fs * 0.58)
                h_est = fs * 1.1
                anchor = node.attrib.get("text-anchor", "start")
                if anchor == "middle":
                    bx0, bx1 = -w_est * 0.5, w_est * 0.5
                elif anchor == "end":
                    bx0, bx1 = -w_est, 0.0
                else:
                    bx0, bx1 = 0.0, w_est
                by0, by1 = -h_est * 0.85, h_est * 0.15

                rad = math.radians(rot_deg)
                cos_r, sin_r = math.cos(rad), math.sin(rad)
                corners = [
                    (
                        cx + x + px * cos_r - py * sin_r,
                        cy + y + px * sin_r + py * cos_r,
                    )
                    for px in (bx0, bx1)
                    for py in (by0, by1)
                ]
                xs = [c[0] for c in corners]
                ys = [c[1] for c in corners]
                bbox = (min(xs), min(ys), max(xs), max(ys))
                # Deduplicate white halo strokes paired directly underneath the same text
                sig = f"text:{txt}:{round(bbox[0], 1)}:{round(bbox[1], 1)}"
                items.append(("text", txt[:28], bbox, sig))
            return

        if tag == "rect" and any(k in role_l for k in ("table", "north", "arrow", "scale", "title", "legend")):
            x = cx + _parse_float_attr(node, "x", 0.0)
            y = cy + _parse_float_attr(node, "y", 0.0)
            rw = _parse_float_attr(node, "width", 0.0)
            rh = _parse_float_attr(node, "height", 0.0)
            if rw > 1.0 and rh > 1.0:
                kind = "widget"
                if "table" in role_l:
                    kind = "table"
                elif "north" in role_l or "arrow" in role_l:
                    kind = "north_arrow"
                elif "scale" in role_l:
                    kind = "scale_bar"
                items.append((kind, role, (x, y, x + rw, y + rh), f"{kind}:{role}"))
            return

        for child in node:
            walk(child, cx, cy, role if role != parent_role else parent_role)

    walk(root, 0.0, 0.0, "")

    overlaps: list[str] = []
    max_area = 0.0
    for i in range(len(items)):
        ka, la, ba, sa = items[i]
        for j in range(i + 1, len(items)):
            kb, lb, bb, sb = items[j]
            if sa == sb:
                continue
            # Allow text labels living strictly inside their own table box
            if (ka == "table" and kb == "text") or (kb == "table" and ka == "text"):
                tb, lb_box = (ba, bb) if ka == "table" else (bb, ba)
                if (
                    lb_box[0] >= tb[0] - 1.0
                    and lb_box[1] >= tb[1] - 1.0
                    and lb_box[2] <= tb[2] + 1.0
                    and lb_box[3] <= tb[3] + 1.0
                ):
                    continue
            area = _boxes_overlap(ba, bb, pad=0.5)
            if area > min_overlap_area:
                max_area = max(max_area, area)
                overlaps.append(f"{ka}({la}) vs {kb}({lb}) area={area:.1f}")

    passed = len(overlaps) == 0
    msg = (
        f"OK: 0 overlaps across {len(items)} SVG items"
        if passed
        else f"{len(overlaps)} SVG overlap(s): " + "; ".join(overlaps[:3])
    )
    return OracleResult(
        name="svg_overlaps",
        passed=passed,
        metric=round(max_area, 2),
        threshold=min_overlap_area,
        message=msg,
    )


def check_oblique_moire(
    image: Image.Image | str | Path,
    threshold: float = 0.22,
) -> OracleResult:
    """Measure 2D FFT high-frequency aliasing energy ratio on oblique textured surfaces."""
    rgb = _load_rgb_float(image)
    lum = _luminance(rgb)
    h, w = lum.shape
    win_y = np.hanning(h)[:, None]
    win_x = np.hanning(w)[None, :]
    ac = (lum - lum.mean()) * (win_y * win_x)
    spec = np.abs(np.fft.fftshift(np.fft.fft2(ac))) ** 2

    cy, cx = h // 2, w // 2
    yy, xx = np.ogrid[:h, :w]
    ry = (yy - cy) / max(1.0, h * 0.5)
    rx = (xx - cx) / max(1.0, w * 0.5)
    r = np.sqrt(rx * rx + ry * ry)

    mid_high = (r >= 0.08) & (r <= 1.0)
    high = (r >= 0.52) & (r <= 0.98)
    total_e = float(spec[mid_high].sum())
    if total_e < 1e-6:
        return OracleResult(
            name="oblique_moire",
            passed=True,
            metric=0.0,
            threshold=threshold,
            message="OK: uniform surface (zero aliasing energy)",
        )
    high_ratio = float(spec[high].sum()) / total_e
    passed = high_ratio <= threshold
    return OracleResult(
        name="oblique_moire",
        passed=passed,
        metric=round(high_ratio, 4),
        threshold=threshold,
        message=(
            f"OK: high-freq aliasing ratio {high_ratio:.4f} <= {threshold}"
            if passed
            else f"moiré detected: high-freq aliasing ratio {high_ratio:.4f} > {threshold}"
        ),
    )


def check_horizon_skirt_corners(
    image: Image.Image | str | Path,
    section_box: bool = False,
    contrast_threshold: float = 0.24,
) -> OracleResult:
    """Verify unclipped renders have no hard earth skirt corners; section-box renders keep sharp soil cut."""
    rgb = _load_rgb_float(image)
    h, w, _ = rgb.shape

    # Inspect the lower 45% left and right flanks where an unclipped earth skirt exposes corners
    y0 = int(h * 0.52)
    y1 = int(h * 0.96)
    roi = rgb[y0:y1, :, :]
    lum = _luminance(roi)

    # Soil/earth skirt heuristic: low-luminance warm brownish band contrasting sharply with bright sky
    is_soil = (
        (roi[..., 0] > roi[..., 2] + 0.04)
        & (roi[..., 0] > 0.10)
        & (roi[..., 0] < 0.52)
        & (lum < 0.42)
    )
    # Sharp vertical cut boundary = strong horizontal luminance step adjacent to soil
    dx = np.abs(lum[:, 1:] - lum[:, :-1])
    soil_edge = (dx > contrast_threshold) & (is_soil[:, 1:] | is_soil[:, :-1])

    # Count vertical runs of sharp soil cut edges
    col_edge_counts = soil_edge.sum(axis=0)
    strong_vertical_edges = int((col_edge_counts >= max(10, int(roi.shape[0] * 0.16))).sum())
    max_col_edge = int(col_edge_counts.max()) if col_edge_counts.size else 0
    edge_frac = float(max_col_edge) / max(1.0, float(roi.shape[0]))

    if section_box:
        # Inside --section-box, we EXPECT a crisp soil cut edge
        passed = strong_vertical_edges >= 1
        return OracleResult(
            name="skirt_corners",
            passed=passed,
            metric=round(edge_frac, 4),
            threshold=0.16,
            message=(
                f"OK: section-box sharp soil cut preserved ({strong_vertical_edges} edge col(s), frac={edge_frac:.3f})"
                if passed
                else f"missing sharp section-box soil cut (edges={strong_vertical_edges}, frac={edge_frac:.3f})"
            ),
        )

    passed = strong_vertical_edges == 0
    return OracleResult(
        name="skirt_corners",
        passed=passed,
        metric=round(edge_frac, 4),
        threshold=0.0,
        message=(
            f"OK: unclipped horizon shows zero hard earth skirt corners (frac={edge_frac:.3f})"
            if passed
            else f"hard earth skirt corner detected ({strong_vertical_edges} vertical cut col(s), frac={edge_frac:.3f})"
        ),
    )


def _synth_brick_wall(with_stripe: bool = False) -> Image.Image:
    w, h = 320, 240
    img = Image.new("RGB", (w, h), (218, 228, 240))  # sky
    draw = ImageDraw.Draw(img)
    # Ground
    draw.rectangle([0, 195, w, h], fill=(95, 130, 72))
    # Brick facade
    draw.rectangle([40, 40, 280, 195], fill=(158, 72, 54))
    for row, y in enumerate(range(44, 192, 10)):
        draw.line([40, y, 280, y], fill=(140, 68, 52), width=1)
        off = 12 if (row % 2) else 0
        for x in range(44 + off, 276, 24):
            draw.line([x, y, x, y + 10], fill=(142, 70, 54), width=1)
    if with_stripe:
        draw.rectangle([40, 118, 280, 124], fill=(215, 215, 212))
    return img


def _synth_downpipe_scene(floating: bool = False) -> Image.Image:
    w, h = 320, 240
    img = Image.new("RGB", (w, h), (218, 228, 240))
    draw = ImageDraw.Draw(img)
    draw.rectangle([0, 195, w, h], fill=(88, 92, 86))  # dark patio/ground
    draw.rectangle([40, 40, 280, 195], fill=(176, 152, 132))  # stucco wall
    bottom_y = 148 if floating else 198
    draw.rectangle([244, 42, 250, bottom_y], fill=(42, 46, 52))
    return img


def _synth_svg(overlap: bool = False) -> str:
    if overlap:
        return """<svg xmlns="http://www.w3.org/2000/svg" width="420" height="297">
          <g data-role="table"><rect x="200" y="100" width="120" height="60" fill="none" stroke="black"/></g>
          <g data-role="north_arrow"><rect x="250" y="120" width="40" height="40" fill="none" stroke="black"/></g>
          <text x="220" y="130" font-size="12">Living Room</text>
          <text x="235" y="132" font-size="12">Kitchen Overlap</text>
        </svg>"""
    return """<svg xmlns="http://www.w3.org/2000/svg" width="420" height="297">
      <g data-role="table">
        <rect x="280" y="40" width="110" height="80" fill="none" stroke="black"/>
        <text x="290" y="60" font-size="10">Door Schedule</text>
      </g>
      <g data-role="north_arrow"><rect x="350" y="230" width="30" height="30" fill="none" stroke="black"/></g>
      <g data-role="scale_bar"><rect x="20" y="250" width="80" height="12" fill="none" stroke="black"/></g>
      <text x="80" y="120" font-size="10">Living Room</text>
      <text x="60" y="180" font-size="10" transform="translate(60,180) rotate(-90)">3200 mm</text>
    </svg>"""


def _synth_oblique_texture(aliased: bool = False) -> Image.Image:
    w, h = 256, 256
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    if aliased:
        # High-frequency diagonal checkerboard near Nyquist causing severe moiré
        pat = 0.5 + 0.45 * np.sign(np.sin(xx * 2.15 + yy * 1.95) * np.sin(xx * 1.85 - yy * 2.25))
    else:
        # Smooth fwidth-antialiased brick gradient band
        pat = 0.55 + 0.14 * np.sin(yy * 0.25) + 0.08 * np.sin(xx * 0.12)
    rgb = np.stack([pat * 0.9, pat * 0.45, pat * 0.35], axis=-1)
    rgb_u8 = np.clip(rgb * 255.0, 0, 255).astype(np.uint8)
    return Image.fromarray(rgb_u8, mode="RGB")


def _synth_horizon_scene(hard_skirt: bool = False, section_box: bool = False) -> Image.Image:
    w, h = 320, 240
    arr = np.zeros((h, w, 3), dtype=np.float32)
    # Sky gradient
    for y in range(h):
        t = y / max(1, h - 1)
        arr[y, :, 0] = 0.55 + 0.35 * t
        arr[y, :, 1] = 0.70 + 0.22 * t
        arr[y, :, 2] = 0.90 + 0.06 * t
    if not hard_skirt:
        # Smooth horizon-faded lawn merging cleanly into horizon sky
        for y in range(130, h):
            alpha = max(0.0, min(1.0, (y - 130) / 70.0))
            lawn = np.array([0.38, 0.54, 0.28], dtype=np.float32)
            arr[y, :, :] = arr[y, :, :] * (1.0 - alpha) + lawn * alpha
    else:
        # Hard rectangular earth skirt slab with crisp vertical cut soil edges
        arr[140:215, 55:265, :] = np.array([0.34, 0.24, 0.16], dtype=np.float32)
        arr[132:142, 55:265, :] = np.array([0.34, 0.52, 0.25], dtype=np.float32)
        if not section_box:
            # Make it visually identical whether unclipped or clipped; oracle flags unclipped!
            pass
    return Image.fromarray(np.clip(arr * 255.0, 0, 255).astype(np.uint8), mode="RGB")


def run_self_test() -> int:
    cases: list[tuple[str, bool, OracleResult]] = [
        ("slab_stripes_clean", True, check_no_exposed_slab_stripes(_synth_brick_wall(False))),
        ("slab_stripes_defect", False, check_no_exposed_slab_stripes(_synth_brick_wall(True))),
        ("downpipe_clean", True, check_no_floating_downpipes(_synth_downpipe_scene(False))),
        ("downpipe_defect", False, check_no_floating_downpipes(_synth_downpipe_scene(True))),
        ("svg_overlaps_clean", True, check_no_svg_overlaps(_synth_svg(False))),
        ("svg_overlaps_defect", False, check_no_svg_overlaps(_synth_svg(True))),
        ("moire_clean", True, check_oblique_moire(_synth_oblique_texture(False))),
        ("moire_defect", False, check_oblique_moire(_synth_oblique_texture(True))),
        ("skirt_unclipped_clean", True, check_horizon_skirt_corners(_synth_horizon_scene(False), False)),
        ("skirt_unclipped_defect", False, check_horizon_skirt_corners(_synth_horizon_scene(True), False)),
        ("skirt_section_box_clean", True, check_horizon_skirt_corners(_synth_horizon_scene(True, True), True)),
        ("skirt_section_box_defect", False, check_horizon_skirt_corners(_synth_horizon_scene(False, True), True)),
    ]

    ok = True
    for label, expected_pass, res in cases:
        matched = res.passed == expected_pass
        if not matched:
            ok = False
        status = "OK" if matched else "MISMATCH"
        print(
            f"[{status}] {label}: passed={res.passed} (expected {expected_pass}) "
            f"metric={res.metric} — {res.message}"
        )

    if ok:
        print(f"visual_oracles self-test PASS ({len(cases)}/{len(cases)})")
        return 0
    print("visual_oracles self-test FAIL", file=sys.stderr)
    return 1


def main() -> int:
    parser = argparse.ArgumentParser(description="OpenBIM visual invariant oracles")
    parser.add_argument("--self-test", action="store_true", help="Run synthetic clean vs defect self-tests")
    parser.add_argument("--image", type=Path, help="Rendered PNG image to inspect")
    parser.add_argument("--svg", type=Path, help="Sheet SVG file to check for overlaps")
    parser.add_argument("--section-box", action="store_true", help="Expect a sharp soil cut edge in --image")
    parser.add_argument("--moire-threshold", type=float, default=0.22)
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    results: list[OracleResult] = []
    if args.image:
        results.append(check_no_exposed_slab_stripes(args.image))
        results.append(check_no_floating_downpipes(args.image))
        results.append(check_oblique_moire(args.image, threshold=args.moire_threshold))
        results.append(check_horizon_skirt_corners(args.image, section_box=args.section_box))
    if args.svg:
        results.append(check_no_svg_overlaps(args.svg))

    if not results:
        parser.error("Provide --self-test, --image, and/or --svg")

    if args.json:
        print(json.dumps([asdict(r) for r in results], indent=2))
    else:
        for r in results:
            tag = "PASS" if r.passed else "FAIL"
            print(f"[{tag}] {r.name}: metric={r.metric} threshold={r.threshold} — {r.message}")

    return 0 if all(r.passed for r in results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
