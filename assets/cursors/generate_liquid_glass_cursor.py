#!/usr/bin/env python3
"""
Generate the Rivet-Liquid-Glass 3D cursor theme (XCursor + Hyprcursor).

Renders high-precision 4x supersampled analytical 2D SDFs with curved meniscus
Fresnel shading, subtle Cauchy dispersion catchlights, clear hollow glass
interiors, and high-contrast optical outer rims so every cursor stays razor
readable on both pure white web pages and pure black terminals — running on
the hardware KMS cursor plane at 0% CPU and 0% GPU.
"""

from __future__ import annotations

import math
import os
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path
from typing import Callable

import numpy as np
from PIL import Image

SIZES = (24, 32, 48)
SS = 4  # 4x supersampling for butter-smooth AA


# ── Analytical 2D SDF primitives (vectorized over HxW grids) ─────────────────

def sd_segment(px: np.ndarray, py: np.ndarray, ax: float, ay: float, bx: float, by: float) -> np.ndarray:
    pax, pay = px - ax, py - ay
    bax, bay = bx - ax, by - ay
    denom = max(bax * bax + bay * bay, 1e-8)
    h = np.clip((pax * bax + pay * bay) / denom, 0.0, 1.0)
    dx = pax - bax * h
    dy = pay - bay * h
    return np.sqrt(dx * dx + dy * dy)


def sd_circle(px: np.ndarray, py: np.ndarray, cx: float, cy: float, r: float) -> np.ndarray:
    return np.sqrt((px - cx) ** 2 + (py - cy) ** 2) - r


def sd_rounded_box(px: np.ndarray, py: np.ndarray, cx: float, cy: float, hx: float, hy: float, r: float) -> np.ndarray:
    qx = np.abs(px - cx) - hx + r
    qy = np.abs(py - cy) - hy + r
    out = np.sqrt(np.maximum(qx, 0.0) ** 2 + np.maximum(qy, 0.0) ** 2)
    inn = np.minimum(np.maximum(qx, qy), 0.0)
    return out + inn - r


def sd_triangle(
    px: np.ndarray, py: np.ndarray,
    x0: float, y0: float,
    x1: float, y1: float,
    x2: float, y2: float,
) -> np.ndarray:
    e0x, e0y = x1 - x0, y1 - y0
    e1x, e1y = x2 - x1, y2 - y1
    e2x, e2y = x0 - x2, y0 - y2
    v0x, v0y = px - x0, py - y0
    v1x, v1y = px - x1, py - y1
    v2x, v2y = px - x2, py - y2

    h0 = np.clip((v0x * e0x + v0y * e0y) / max(e0x * e0x + e0y * e0y, 1e-8), 0.0, 1.0)
    h1 = np.clip((v1x * e1x + v1y * e1y) / max(e1x * e1x + e1y * e1y, 1e-8), 0.0, 1.0)
    h2 = np.clip((v2x * e2x + v2y * e2y) / max(e2x * e2x + e2y * e2y, 1e-8), 0.0, 1.0)

    pq0x, pq0y = v0x - e0x * h0, v0y - e0y * h0
    pq1x, pq1y = v1x - e1x * h1, v1y - e1y * h1
    pq2x, pq2y = v2x - e2x * h2, v2y - e2y * h2

    s = 1.0 if (e0x * e2y - e0y * e2x) >= 0.0 else -1.0
    d0 = pq0x * pq0x + pq0y * pq0y
    d1 = pq1x * pq1x + pq1y * pq1y
    d2 = pq2x * pq2x + pq2y * pq2y
    c0 = s * (v0x * e0y - v0y * e0x)
    c1 = s * (v1x * e1y - v1y * e1x)
    c2 = s * (v2x * e2y - v2y * e2x)

    dmin = np.minimum(np.minimum(d0, d1), d2)
    cmin = np.minimum(np.minimum(c0, c1), c2)
    return -np.sqrt(np.maximum(dmin, 0.0)) * np.where(cmin >= 0.0, 1.0, -1.0)


def smin(a: np.ndarray, b: np.ndarray, k: float) -> np.ndarray:
    h = np.clip(0.5 + 0.5 * (b - a) / k, 0.0, 1.0)
    return b * (1.0 - h) + a * h - k * h * (1.0 - h)


def smoothstep(e0: float, e1: float, x: np.ndarray) -> np.ndarray:
    t = np.clip((x - e0) / (e1 - e0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


# ── Cursor SDF definitions in normalized [0..24] logical coordinate space ────

def sdf_default(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    tri = sd_triangle(px, py, 3.2, 2.4, 3.2, 18.2, 14.4, 13.6) - 1.05
    stem = sd_segment(px, py, 7.2, 13.0, 10.6, 20.6) - 1.55
    return smin(tri, stem, 1.1)


def sdf_pointer(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    # Sleek modern crystal pointing hand (index finger tip at (9.5, 2.5))
    index = sd_segment(px, py, 9.5, 3.0, 9.5, 11.2) - 1.65
    palm = sd_rounded_box(px, py, 12.2, 14.8, 4.9, 4.4, 3.0)
    thumb = sd_segment(px, py, 6.2, 12.4, 8.8, 15.6) - 1.55
    f2 = sd_segment(px, py, 12.6, 8.6, 12.6, 12.0) - 1.45
    f3 = sd_segment(px, py, 15.2, 9.4, 15.2, 12.6) - 1.35
    f4 = sd_segment(px, py, 17.4, 10.8, 17.4, 13.4) - 1.20
    d = smin(index, palm, 1.0)
    d = smin(d, thumb, 1.1)
    d = smin(d, f2, 0.7)
    d = smin(d, f3, 0.7)
    d = smin(d, f4, 0.7)
    return d


def sdf_text(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    stem = sd_segment(px, py, 12.0, 4.2, 12.0, 19.8) - 1.05
    top = sd_segment(px, py, 8.6, 3.8, 15.4, 3.8) - 0.95
    bot = sd_segment(px, py, 8.6, 20.2, 15.4, 20.2) - 0.95
    return smin(stem, np.minimum(top, bot), 0.9)


def sdf_crosshair(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    h1 = sd_segment(px, py, 3.5, 12.0, 8.8, 12.0) - 1.0
    h2 = sd_segment(px, py, 15.2, 12.0, 20.5, 12.0) - 1.0
    v1 = sd_segment(px, py, 12.0, 3.5, 12.0, 8.8) - 1.0
    v2 = sd_segment(px, py, 12.0, 15.2, 12.0, 20.5) - 1.0
    ring = np.abs(sd_circle(px, py, 12.0, 12.0, 3.0)) - 0.85
    return np.minimum(np.minimum(np.minimum(h1, h2), np.minimum(v1, v2)), ring)


def sdf_grab(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    palm = sd_rounded_box(px, py, 12.0, 14.2, 4.8, 4.2, 3.2)
    f1 = sd_segment(px, py, 8.2, 6.4, 8.6, 11.2) - 1.3
    f2 = sd_segment(px, py, 11.0, 5.4, 11.2, 10.8) - 1.35
    f3 = sd_segment(px, py, 13.8, 5.8, 13.6, 10.8) - 1.35
    f4 = sd_segment(px, py, 16.4, 7.6, 15.8, 11.6) - 1.25
    th = sd_segment(px, py, 5.8, 12.8, 8.4, 15.2) - 1.35
    d = smin(palm, f1, 0.8)
    d = smin(d, f2, 0.8)
    d = smin(d, f3, 0.8)
    d = smin(d, f4, 0.8)
    d = smin(d, th, 1.0)
    return d


def sdf_grabbing(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    return sd_rounded_box(px, py, 12.0, 12.6, 5.2, 4.6, 3.8)


def sdf_double_arrow(angle_deg: float) -> Callable[[np.ndarray, np.ndarray], np.ndarray]:
    rad = math.radians(angle_deg)
    ca, sa = math.cos(rad), math.sin(rad)

    def _fn(px: np.ndarray, py: np.ndarray) -> np.ndarray:
        dx, dy = px - 12.0, py - 12.0
        rx = dx * ca + dy * sa
        ry = -dx * sa + dy * ca
        shaft = sd_segment(rx, ry, -5.6, 0.0, 5.6, 0.0) - 1.2
        head1 = sd_triangle(rx, ry, -9.2, 0.0, -4.4, -3.5, -4.4, 3.5) - 0.7
        head2 = sd_triangle(rx, ry, 9.2, 0.0, 4.4, 3.5, 4.4, -3.5) - 0.7
        return smin(shaft, np.minimum(head1, head2), 0.65)

    return _fn


def sdf_move(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    return np.minimum(sdf_double_arrow(0.0)(px, py), sdf_double_arrow(90.0)(px, py))


def sdf_not_allowed(px: np.ndarray, py: np.ndarray) -> np.ndarray:
    ring = np.abs(sd_circle(px, py, 12.0, 12.0, 7.2)) - 1.55
    slash = sd_segment(px, py, 7.1, 7.1, 16.9, 16.9) - 1.35
    return smin(ring, slash, 0.6)


def sdf_wait_frame(frame_idx: int, total_frames: int) -> Callable[[np.ndarray, np.ndarray], np.ndarray]:
    ang = (2.0 * math.pi * frame_idx) / total_frames

    def _fn(px: np.ndarray, py: np.ndarray) -> np.ndarray:
        ring = np.abs(sd_circle(px, py, 12.0, 12.0, 6.6)) - 1.85
        # Orbiting liquid droplet bead along the crystal ring
        bx = 12.0 + 6.6 * math.cos(ang)
        by = 12.0 + 6.6 * math.sin(ang)
        bead = sd_circle(px, py, bx, by, 2.7)
        return smin(ring, bead, 1.35)

    return _fn


def sdf_progress_frame(frame_idx: int, total_frames: int) -> Callable[[np.ndarray, np.ndarray], np.ndarray]:
    ang = (2.0 * math.pi * frame_idx) / total_frames

    def _fn(px: np.ndarray, py: np.ndarray) -> np.ndarray:
        # Compact pointer + orbiting liquid glass spinner ring at bottom-right
        tri = sd_triangle(px, py, 2.8, 2.2, 2.8, 14.4, 11.4, 10.8) - 0.9
        stem = sd_segment(px, py, 6.0, 10.4, 8.6, 16.2) - 1.25
        ptr = smin(tri, stem, 0.9)
        ring = np.abs(sd_circle(px, py, 16.6, 16.8, 4.1)) - 1.15
        bx = 16.6 + 4.1 * math.cos(ang)
        by = 16.8 + 4.1 * math.sin(ang)
        bead = sd_circle(px, py, bx, by, 1.85)
        return np.minimum(ptr, smin(ring, bead, 0.85))

    return _fn


# ── 3D Liquid Glass Optical Renderer ─────────────────────────────────────────

def render_glass_cursor(
    sdf_fn: Callable[[np.ndarray, np.ndarray], np.ndarray],
    size: int,
    tint_rgb: tuple[float, float, float] | None = None,
) -> Image.Image:
    hi = size * SS
    coords = (np.arange(hi, dtype=np.float32) + 0.5) * (24.0 / hi)
    px, py = np.meshgrid(coords, coords)

    d = sdf_fn(px, py)
    # Analytical central-difference normals in logical 0..24 space
    eps = 0.08
    gx = sdf_fn(px + eps, py) - sdf_fn(px - eps, py)
    gy = sdf_fn(px, py + eps) - sdf_fn(px, py - eps)
    glen = np.maximum(np.sqrt(gx * gx + gy * gy), 1e-5)
    nx = gx / glen
    ny = gy / glen

    # Soft floating shadow beneath the glass cursor
    d_sh = sdf_fn(px - 0.65, py - 1.45)
    sh = np.where(d_sh < 0.0, 0.28, (np.maximum(1.0 - d_sh / 3.4, 0.0) ** 2.2) * 0.28)

    # Anti-aliased silhouette mask
    aa = 0.55 * (24.0 / size)
    mask = smoothstep(aa, -aa, d)

    # Curved 3D meniscus profile: hollow clear interior, curved optical rim
    edge_dist = np.maximum(-d, 0.0)
    bw = 2.65
    u_rim = np.clip(1.0 - edge_dist / bw, 0.0, 1.0)
    u_sm = u_rim * u_rim * (3.0 - 2.0 * u_rim)

    # Schlick Fresnel (IOR = 1.50)
    sin_t1 = np.power(u_sm, 0.78) * 0.945
    cos_t1 = np.sqrt(np.maximum(1.0 - sin_t1 * sin_t1, 0.0))
    r0 = ((1.50 - 1.0) / (1.50 + 1.0)) ** 2
    fresnel = r0 + (1.0 - r0) * np.power(1.0 - cos_t1, 5.0)

    # Dual studio directional lights (top-left primary catchlight, bottom-right bounce)
    l1x, l1y = -0.56 / math.hypot(0.56, 0.83), -0.83 / math.hypot(0.56, 0.83)
    l2x, l2y = 0.54 / math.hypot(0.54, 0.84), 0.84 / math.hypot(0.54, 0.84)
    ndl1 = np.maximum(nx * l1x + ny * l1y, 0.0)
    ndl2 = np.maximum(nx * l2x + ny * l2y, 0.0)

    # Optical base: clear hollow glass with delicate cool-crystal tint + subtle Cauchy dispersion
    if tint_rgb is not None:
        base_r = np.full_like(d, tint_rgb[0])
        base_g = np.full_like(d, tint_rgb[1])
        base_b = np.full_like(d, tint_rgb[2])
    else:
        # Subtle prismatic dispersion: whisper of warm-white/cyan on top-left, cool sapphire on bottom-right
        base_r = 0.88 + 0.12 * (ndl1 ** 1.4) - 0.10 * (ndl2 ** 1.4) * u_sm
        base_g = 0.92 + 0.08 * (ndl1 ** 1.3) - 0.05 * (ndl2 ** 1.4) * u_sm
        base_b = 0.98 + 0.02 * ndl1 + 0.02 * ndl2

    # Crisp specular Fresnel catchlight on curved meniscus
    rim_zone = smoothstep(0.28, 1.0, u_rim)
    spec = np.clip((0.35 + 0.65 * (ndl1 ** 1.7) + 0.38 * (ndl2 ** 2.1)) * (0.32 + 0.68 * fresnel) * rim_zone, 0.0, 1.0)
    cr = np.clip(base_r * (1.0 - 0.12 * (ndl2 ** 1.3) * u_sm) + (1.0 - base_r) * spec * 0.92, 0.0, 1.0)
    cg = np.clip(base_g * (1.0 - 0.12 * (ndl2 ** 1.3) * u_sm) + (1.0 - base_g) * spec * 0.94, 0.0, 1.0)
    cb = np.clip(base_b * (1.0 - 0.10 * (ndl2 ** 1.3) * u_sm) + (1.0 - base_b) * spec * 0.98, 0.0, 1.0)

    # Whisper-thin dark optical refraction contour right at the outermost silhouette (edge_dist < 0.85)
    # so the clear glass pointer stays effortlessly crisp on pure white web pages!
    outer_contour = smoothstep(0.95, 0.15, edge_dist) * (0.62 - 0.28 * (ndl1 ** 1.5))
    cr = cr * (1.0 - outer_contour) + 0.06 * outer_contour
    cg = cg * (1.0 - outer_contour) + 0.07 * outer_contour
    cb = cb * (1.0 - outer_contour) + 0.11 * outer_contour

    # Hollow clear interior alpha (~0.34), rising smoothly to ~0.92 on the curved meniscus & contour
    glass_a = np.clip(0.32 + 0.46 * (u_sm ** 1.15) + 0.20 * spec + 0.28 * outer_contour, 0.0, 0.95) * mask

    # Composite glass over soft drop shadow (straight alpha -> PIL RGBA)
    sh_a = sh * (1.0 - mask)
    out_a = glass_a + sh_a * (1.0 - glass_a)
    safe_a = np.maximum(out_a, 1e-6)
    out_r = np.clip((cr * glass_a) / safe_a, 0.0, 1.0)
    out_g = np.clip((cg * glass_a) / safe_a, 0.0, 1.0)
    out_b = np.clip((cb * glass_a) / safe_a, 0.0, 1.0)

    rgba = np.stack([
        (out_r * 255.0 + 0.5).astype(np.uint8),
        (out_g * 255.0 + 0.5).astype(np.uint8),
        (out_b * 255.0 + 0.5).astype(np.uint8),
        (np.clip(out_a, 0.0, 1.0) * 255.0 + 0.5).astype(np.uint8),
    ], axis=-1)

    img = Image.fromarray(rgba, mode="RGBA")
    return img.resize((size, size), Image.Resampling.LANCZOS)


# ── Pure-Python XCursor Binary Writer ────────────────────────────────────────

XCURSOR_MAGIC = b"Xcur"
XCURSOR_VERSION = 0x00010000
XCURSOR_IMAGE_TYPE = 0xFFFD0002
XCURSOR_IMAGE_VERSION = 1


def write_xcursor(path: Path, frames: list[tuple[int, int, int, int, Image.Image]]) -> None:
    """
    frames: list of (nominal_size, xhot, yhot, delay_ms, PIL.Image RGBA)
    """
    header_size = 16
    ntoc = len(frames)
    toc_size = ntoc * 12
    offset = header_size + toc_size

    toc_entries = []
    chunks = []
    for nominal, xhot, yhot, delay_ms, img in frames:
        w, h = img.size
        arr = np.asarray(img, dtype=np.uint32)
        a = arr[:, :, 3]
        # Premultiplied ARGB32 little-endian
        r = (arr[:, :, 0] * a + 127) // 255
        g = (arr[:, :, 1] * a + 127) // 255
        b = (arr[:, :, 2] * a + 127) // 255
        pixels = ((a << 24) | (r << 16) | (g << 8) | b).astype("<u4").tobytes()

        chunk_hdr = struct.pack(
            "<IIIIIIIII",
            36,
            XCURSOR_IMAGE_TYPE,
            nominal,
            XCURSOR_IMAGE_VERSION,
            w,
            h,
            xhot,
            yhot,
            delay_ms,
        )
        toc_entries.append(struct.pack("<III", XCURSOR_IMAGE_TYPE, nominal, offset))
        chunks.append(chunk_hdr + pixels)
        offset += len(chunk_hdr) + len(pixels)

    hdr = struct.pack("<4sIII", XCURSOR_MAGIC, header_size, XCURSOR_VERSION, ntoc)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(hdr + b"".join(toc_entries) + b"".join(chunks))


# ── Theme Specification & Aliases ────────────────────────────────────────────

CURSORS: dict[str, dict] = {
    "default": {
        "sdf": sdf_default,
        "hotspot": (2.5, 2.0),
        "aliases": ["left_ptr", "arrow", "top_left_arrow", "right_ptr"],
    },
    "pointer": {
        "sdf": sdf_pointer,
        "hotspot": (9.5, 2.5),
        "aliases": ["hand2", "hand1", "pointing_hand", "link", "alias"],
    },
    "text": {
        "sdf": sdf_text,
        "hotspot": (12.0, 12.0),
        "aliases": ["xterm", "ibeam", "vertical-text"],
    },
    "crosshair": {
        "sdf": sdf_crosshair,
        "hotspot": (12.0, 12.0),
        "aliases": ["cross", "tcross", "plus", "cell", "copy", "dnd-copy"],
    },
    "grab": {
        "sdf": sdf_grab,
        "hotspot": (12.0, 12.0),
        "aliases": ["openhand", "hand"],
    },
    "grabbing": {
        "sdf": sdf_grabbing,
        "hotspot": (12.0, 12.0),
        "aliases": ["closedhand", "dnd-move", "dnd-none"],
    },
    "move": {
        "sdf": sdf_move,
        "hotspot": (12.0, 12.0),
        "aliases": ["fleur", "all-scroll", "size_all"],
    },
    "ew-resize": {
        "sdf": sdf_double_arrow(0.0),
        "hotspot": (12.0, 12.0),
        "aliases": ["sb_h_double_arrow", "h_double_arrow", "e-resize", "w-resize", "col-resize", "size_hor", "left_side", "right_side"],
    },
    "ns-resize": {
        "sdf": sdf_double_arrow(90.0),
        "hotspot": (12.0, 12.0),
        "aliases": ["sb_v_double_arrow", "v_double_arrow", "n-resize", "s-resize", "row-resize", "size_ver", "top_side", "bottom_side"],
    },
    "nwse-resize": {
        "sdf": sdf_double_arrow(45.0),
        "hotspot": (12.0, 12.0),
        "aliases": ["bd_double_arrow", "nw-resize", "se-resize", "size_fdiag", "top_left_corner", "bottom_right_corner"],
    },
    "nesw-resize": {
        "sdf": sdf_double_arrow(-45.0),
        "hotspot": (12.0, 12.0),
        "aliases": ["fd_double_arrow", "ne-resize", "sw-resize", "size_bdiag", "top_right_corner", "bottom_left_corner"],
    },
    "not-allowed": {
        "sdf": sdf_not_allowed,
        "hotspot": (12.0, 12.0),
        "tint": (1.0, 0.42, 0.42),
        "aliases": ["crossed_circle", "no-drop", "dnd-no-drop", "forbidden"],
    },
    "wait": {
        "animated": sdf_wait_frame,
        "frames": 12,
        "delay": 55,
        "hotspot": (12.0, 12.0),
        "aliases": ["watch"],
    },
    "progress": {
        "animated": sdf_progress_frame,
        "frames": 12,
        "delay": 55,
        "hotspot": (2.5, 2.0),
        "aliases": ["left_ptr_watch", "half-busy"],
    },
}


def build_theme(dest_dir: Path) -> None:
    cursors_dir = dest_dir / "cursors"
    if dest_dir.exists():
        shutil.rmtree(dest_dir)
    cursors_dir.mkdir(parents=True, exist_ok=True)

    # Also build Hyprcursor source directory for hyprcursor-util --create
    with tempfile.TemporaryDirectory(prefix="rivet-hyprcursor-") as tmp:
        hc_src = Path(tmp) / "src"
        hc_cursors = hc_src / "hyprcursors"
        hc_cursors.mkdir(parents=True, exist_ok=True)
        (hc_src / "manifest.hl").write_text(
            "name = Rivet-Liquid-Glass\n"
            "description = 3D Liquid Glass hardware cursor theme for Rivet\n"
            "version = 0.1\n"
            "cursors_directory = hyprcursors\n",
            encoding="utf-8",
        )

        for name, spec in CURSORS.items():
            hx_norm, hy_norm = spec["hotspot"]
            tint = spec.get("tint")
            xcur_frames: list[tuple[int, int, int, int, Image.Image]] = []
            hc_entry_dir = hc_cursors / name
            hc_entry_dir.mkdir(parents=True, exist_ok=True)
            meta_lines = [
                "resize_algorithm = bilinear",
                f"hotspot_x = {hx_norm / 24.0:.4f}",
                f"hotspot_y = {hy_norm / 24.0:.4f}",
                "",
            ]
            for alias in spec["aliases"]:
                meta_lines.append(f"define_override = {alias}")
            meta_lines.append("")

            if "animated" in spec:
                n_frames = spec["frames"]
                delay = spec["delay"]
                anim_fn = spec["animated"]
                for size in SIZES:
                    xhot = max(0, min(size - 1, round(hx_norm * size / 24.0)))
                    yhot = max(0, min(size - 1, round(hy_norm * size / 24.0)))
                    for fi in range(n_frames):
                        img = render_glass_cursor(anim_fn(fi, n_frames), size, tint)
                        xcur_frames.append((size, xhot, yhot, delay, img))
                        fname = f"{name}_{size}_{fi:02d}.png"
                        img.save(hc_entry_dir / fname)
                        meta_lines.append(f"define_size = {size}, {fname}, {delay}")
            else:
                sdf_fn = spec["sdf"]
                for size in SIZES:
                    xhot = max(0, min(size - 1, round(hx_norm * size / 24.0)))
                    yhot = max(0, min(size - 1, round(hy_norm * size / 24.0)))
                    img = render_glass_cursor(sdf_fn, size, tint)
                    xcur_frames.append((size, xhot, yhot, 50, img))
                    fname = f"{name}_{size}.png"
                    img.save(hc_entry_dir / fname)
                    meta_lines.append(f"define_size = {size}, {fname}")

            (hc_entry_dir / "meta.hl").write_text("\n".join(meta_lines) + "\n", encoding="utf-8")

            # Write XCursor binary + symlinks for all standard aliases
            write_xcursor(cursors_dir / name, xcur_frames)
            for alias in spec["aliases"]:
                link = cursors_dir / alias
                if not link.exists() and not link.is_symlink():
                    os.symlink(name, link)

        # Write index.theme for XCursor / GTK / Qt discovery
        (dest_dir / "index.theme").write_text(
            "[Icon Theme]\n"
            "Name=Rivet-Liquid-Glass\n"
            "Comment=3D Liquid Glass cursor theme for Rivet\n"
            "Inherits=hicolor\n",
            encoding="utf-8",
        )

        # Compile native Hyprcursor theme if hyprcursor-util is installed
        if shutil.which("hyprcursor-util"):
            hc_out = Path(tmp) / "out"
            hc_out.mkdir(parents=True, exist_ok=True)
            subprocess.run(
                ["hyprcursor-util", "--create", str(hc_src), "-o", str(hc_out)],
                check=True,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
            )
            built_root = hc_out / "theme_Rivet-Liquid-Glass"
            if built_root.is_dir():
                if (built_root / "hyprcursors").is_dir():
                    shutil.copytree(built_root / "hyprcursors", dest_dir / "hyprcursors")
                if (built_root / "manifest.hl").is_file():
                    shutil.copy2(built_root / "manifest.hl", dest_dir / "manifest.hl")


if __name__ == "__main__":
    target = Path.home() / ".local" / "share" / "icons" / "Rivet-Liquid-Glass"
    build_theme(target)
    print(f"Generated Rivet-Liquid-Glass cursor theme at {target}")
