#!/usr/bin/env python3
"""
Rivet-Cursor Generator — Apple-inspired modern, minimal AMOLED cursor theme.
Generates both a standard multi-DPI XCursor theme (24/32/48/64px) and a native
Hyprcursor theme, plus a visual preview sheet for QA.
"""

from __future__ import annotations

import math
import os
import shutil
import struct
import subprocess
import sys
from pathlib import Path
from typing import Callable

import cairo
from PIL import Image, ImageFilter

SIZES = [24, 32, 48, 64]
THEME_NAME = "Rivet-Cursor"
THEME_COMMENT = "Minimal Apple-inspired cursor theme for Rivet"

# XCursor binary format constants (libXcursor spec)
XCUR_MAGIC = b"Xcur"
XCUR_HEADER_SIZE = 16
XCUR_VERSION = 0x00010000
XCUR_TYPE_IMAGE = 0xFFFD0002
XCUR_IMAGE_VERSION = 1


def render_with_shadow(
    size: int,
    draw_fn: Callable[[cairo.Context, float], None],
    shadow_alpha: float = 0.34,
) -> Image.Image:
    """Renders a cursor at 2x supersampling with soft Apple ambient drop shadow."""
    ss = 2
    canvas_sz = size * ss
    scale = canvas_sz / 32.0

    # 1. Draw crisp vector foreground at 2x supersampling
    fg_surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, canvas_sz, canvas_sz)
    cr = cairo.Context(fg_surf)
    cr.set_antialias(cairo.ANTIALIAS_BEST)
    cr.scale(scale, scale)
    draw_fn(cr, 32.0)
    fg_surf.flush()

    fg_rgba = Image.frombuffer(
        "RGBA",
        (canvas_sz, canvas_sz),
        fg_surf.get_data(),
        "raw",
        "BGRA",
        0,
        1,
    ).copy()

    # 2. Build soft ambient drop shadow from alpha channel
    alpha = fg_rgba.getchannel("A")
    shadow_a = alpha.point(lambda a: int(a * shadow_alpha))
    shadow = Image.new("RGBA", (canvas_sz, canvas_sz), (0, 0, 0, 0))
    shadow.putalpha(shadow_a)
    blur_r = max(1.0, 1.35 * (size / 24.0) * ss)
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=blur_r))

    out = Image.new("RGBA", (canvas_sz, canvas_sz), (0, 0, 0, 0))
    dy = max(1, int(round(0.85 * (size / 24.0) * ss)))
    dx = max(0, int(round(0.25 * (size / 24.0) * ss)))
    out.alpha_composite(shadow, (dx, dy))
    out.alpha_composite(fg_rgba, (0, 0))

    return out.resize((size, size), Image.Resampling.LANCZOS)


def stroke_and_fill_apple(
    cr: cairo.Context,
    fill_rgba=(0.05, 0.05, 0.07, 1.0),
    stroke_rgba=(1.0, 1.0, 1.0, 0.98),
    stroke_w: float = 1.65,
) -> None:
    """Classic Apple modern cursor look: crisp white outer halo + deep obsidian fill."""
    cr.set_line_join(cairo.LINE_JOIN_ROUND)
    cr.set_line_cap(cairo.LINE_CAP_ROUND)
    cr.set_source_rgba(*stroke_rgba)
    cr.set_line_width(stroke_w * 2.0)
    cr.stroke_preserve()
    cr.set_source_rgba(*fill_rgba)
    cr.fill()


# ── CURSOR VECTOR GLYPHS (32x32 logical coordinate space) ─────────────────


def draw_default(cr: cairo.Context, _s: float) -> None:
    """Sculpted modern macOS pointer arrow (hotspot: 6, 4)."""
    cr.move_to(6.2, 4.2)
    cr.line_to(6.2, 23.6)
    cr.line_to(11.1, 18.9)
    cr.line_to(14.5, 26.4)
    cr.curve_to(14.9, 27.3, 16.0, 27.6, 16.9, 27.2)
    cr.curve_to(17.7, 26.8, 18.0, 25.7, 17.6, 24.8)
    cr.line_to(14.2, 17.5)
    cr.line_to(20.6, 17.5)
    cr.close_path()
    stroke_and_fill_apple(cr, stroke_w=1.55)


def draw_pointer_hand(cr: cairo.Context, _s: float) -> None:
    """Clean Apple-style minimal pointing hand (hotspot: 12, 4)."""
    cr.move_to(11.6, 4.2)
    cr.curve_to(10.4, 4.2, 9.7, 5.0, 9.7, 6.2)
    cr.line_to(9.7, 16.2)
    # Thumb
    cr.line_to(7.5, 14.3)
    cr.curve_to(6.4, 13.5, 5.1, 14.2, 5.2, 15.5)
    cr.curve_to(5.3, 16.3, 6.0, 17.1, 7.0, 18.2)
    cr.line_to(10.5, 23.6)
    cr.curve_to(11.6, 25.3, 13.4, 26.3, 15.6, 26.3)
    cr.line_to(18.6, 26.3)
    cr.curve_to(21.6, 26.3, 23.4, 24.4, 23.6, 21.4)
    cr.line_to(23.8, 15.2)
    # Pinky
    cr.curve_to(23.8, 13.7, 22.8, 12.9, 21.7, 12.9)
    cr.curve_to(20.9, 12.9, 20.4, 13.3, 20.1, 13.8)
    # Ring finger
    cr.line_to(20.1, 12.9)
    cr.curve_to(20.1, 11.7, 19.2, 11.0, 18.1, 11.0)
    cr.curve_to(17.2, 11.0, 16.7, 11.4, 16.4, 12.0)
    # Middle finger
    cr.line_to(16.4, 11.5)
    cr.curve_to(16.4, 10.3, 15.5, 9.6, 14.4, 9.6)
    cr.curve_to(13.9, 9.6, 13.6, 9.8, 13.4, 10.0)
    cr.line_to(13.4, 6.2)
    cr.curve_to(13.4, 5.0, 12.7, 4.2, 11.6, 4.2)
    cr.close_path()
    # White glove fill with crisp obsidian outline (iconic macOS pointing hand)
    stroke_and_fill_apple(
        cr,
        fill_rgba=(0.98, 0.98, 0.99, 1.0),
        stroke_rgba=(0.06, 0.06, 0.08, 0.96),
        stroke_w=1.45,
    )
    # Subtle minimal finger crease lines
    cr.set_source_rgba(0.08, 0.08, 0.11, 0.42)
    cr.set_line_width(1.0)
    cr.set_line_cap(cairo.LINE_CAP_ROUND)
    for fx, y0, y1 in [(13.5, 13.8, 17.5), (16.5, 13.8, 17.5), (19.9, 14.4, 17.5)]:
        cr.move_to(fx, y0)
        cr.line_to(fx, y1)
    cr.stroke()


def draw_text(cr: cairo.Context, _s: float) -> None:
    """Minimal Apple I-beam cursor readable on both pure black and white (hotspot: 16, 16)."""
    def path() -> None:
        cr.move_to(12.2, 6.0)
        cr.curve_to(14.0, 6.0, 15.6, 6.4, 16.0, 7.6)
        cr.curve_to(16.4, 6.4, 18.0, 6.0, 19.8, 6.0)
        cr.move_to(16.0, 7.2)
        cr.line_to(16.0, 24.8)
        cr.move_to(12.2, 26.0)
        cr.curve_to(14.0, 26.0, 15.6, 25.6, 16.0, 24.4)
        cr.curve_to(16.4, 25.6, 18.0, 26.0, 19.8, 26.0)

    cr.set_line_cap(cairo.LINE_CAP_ROUND)
    cr.set_line_join(cairo.LINE_JOIN_ROUND)
    path()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96)
    cr.set_line_width(4.2)
    cr.stroke()
    path()
    cr.set_source_rgba(0.05, 0.05, 0.07, 1.0)
    cr.set_line_width(1.9)
    cr.stroke()


def draw_crosshair(cr: cairo.Context, _s: float) -> None:
    """Precision thin crosshair with center optical gap (hotspot: 16, 16)."""
    def path() -> None:
        cr.move_to(16.0, 5.5)
        cr.line_to(16.0, 13.0)
        cr.move_to(16.0, 19.0)
        cr.line_to(16.0, 26.5)
        cr.move_to(5.5, 16.0)
        cr.line_to(13.0, 16.0)
        cr.move_to(19.0, 16.0)
        cr.line_to(26.5, 16.0)

    cr.set_line_cap(cairo.LINE_CAP_ROUND)
    path()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.94)
    cr.set_line_width(3.6)
    cr.stroke()
    path()
    cr.set_source_rgba(0.05, 0.05, 0.07, 1.0)
    cr.set_line_width(1.6)
    cr.stroke()
    cr.arc(16.0, 16.0, 1.4, 0.0, math.tau)
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.95)
    cr.fill()
    cr.arc(16.0, 16.0, 0.8, 0.0, math.tau)
    cr.set_source_rgba(0.05, 0.05, 0.07, 1.0)
    cr.fill()


def draw_double_arrow(cr: cairo.Context, angle_rad: float) -> None:
    """Crisp Apple double-headed resize arrow at any angle (hotspot: 16, 16)."""
    cr.save()
    cr.translate(16.0, 16.0)
    cr.rotate(angle_rad)
    # Single continuous polygon for sleek, razor-sharp double arrow
    cr.move_to(-10.8, 0.0)
    cr.line_to(-5.2, -4.6)
    cr.line_to(-5.2, -1.7)
    cr.line_to(5.2, -1.7)
    cr.line_to(5.2, -4.6)
    cr.line_to(10.8, 0.0)
    cr.line_to(5.2, 4.6)
    cr.line_to(5.2, 1.7)
    cr.line_to(-5.2, 1.7)
    cr.line_to(-5.2, 4.6)
    cr.close_path()
    stroke_and_fill_apple(cr, stroke_w=1.35)
    cr.restore()


def draw_move(cr: cairo.Context, _s: float) -> None:
    """Minimal 4-way move cursor (hotspot: 16, 16)."""
    cr.save()
    cr.translate(16.0, 16.0)
    pts = [
        (0.0, -10.5), (3.8, -6.2), (1.5, -6.2), (1.5, -1.5),
        (6.2, -1.5), (6.2, -3.8), (10.5, 0.0), (6.2, 3.8),
        (6.2, 1.5), (1.5, 1.5), (1.5, 6.2), (3.8, 6.2),
        (0.0, 10.5), (-3.8, 6.2), (-1.5, 6.2), (-1.5, 1.5),
        (-6.2, 1.5), (-6.2, 3.8), (-10.5, 0.0), (-6.2, -3.8),
        (-6.2, -1.5), (-1.5, -1.5), (-1.5, -6.2), (-3.8, -6.2),
    ]
    cr.move_to(*pts[0])
    for p in pts[1:]:
        cr.line_to(*p)
    cr.close_path()
    stroke_and_fill_apple(cr, stroke_w=1.3)
    cr.restore()


def draw_grab(cr: cairo.Context, closed: bool) -> None:
    """Minimal open/closed hand for drag/pan (hotspot: 16, 16)."""
    if closed:
        # Compact closed fist
        cr.move_to(9.0, 14.5)
        cr.curve_to(8.8, 12.4, 10.4, 11.2, 12.2, 11.8)
        cr.curve_to(12.6, 10.4, 14.8, 10.2, 15.8, 11.4)
        cr.curve_to(16.6, 10.4, 18.8, 10.6, 19.4, 12.0)
        cr.curve_to(20.8, 11.6, 22.6, 12.6, 22.6, 14.6)
        cr.line_to(22.4, 19.5)
        cr.curve_to(22.2, 22.8, 20.0, 24.6, 16.8, 24.6)
        cr.line_to(14.4, 24.6)
        cr.curve_to(11.4, 24.6, 9.6, 22.8, 9.0, 19.8)
        cr.close_path()
    else:
        # Open relaxed palm
        cr.move_to(9.2, 15.5)
        cr.line_to(8.0, 13.5)
        cr.curve_to(7.0, 12.2, 5.4, 13.0, 5.9, 14.6)
        cr.line_to(8.6, 20.6)
        cr.curve_to(9.8, 23.6, 12.0, 25.2, 15.2, 25.2)
        cr.line_to(18.0, 25.2)
        cr.curve_to(21.2, 25.2, 23.2, 23.0, 23.5, 19.8)
        cr.line_to(24.0, 11.8)
        cr.curve_to(24.1, 10.2, 22.2, 9.8, 21.6, 11.2)
        cr.line_to(20.8, 14.0)
        cr.line_to(20.6, 8.6)
        cr.curve_to(20.5, 7.0, 18.4, 7.0, 18.2, 8.6)
        cr.line_to(17.8, 13.4)
        cr.line_to(17.2, 7.4)
        cr.curve_to(17.0, 5.8, 14.8, 5.8, 14.7, 7.4)
        cr.line_to(14.5, 13.4)
        cr.line_to(13.2, 8.4)
        cr.curve_to(12.8, 6.8, 10.6, 7.2, 10.9, 8.9)
        cr.line_to(11.6, 14.8)
        cr.close_path()
    stroke_and_fill_apple(
        cr,
        fill_rgba=(0.98, 0.98, 0.99, 1.0),
        stroke_rgba=(0.06, 0.06, 0.08, 0.96),
        stroke_w=1.4,
    )


def draw_not_allowed(cr: cairo.Context, _s: float) -> None:
    """Minimal Apple prohibited ring (hotspot: 16, 16)."""
    cr.arc(16.0, 16.0, 9.2, 0.0, math.tau)
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96)
    cr.set_line_width(4.8)
    cr.stroke()

    cr.arc(16.0, 16.0, 9.2, 0.0, math.tau)
    cr.set_source_rgba(0.95, 0.26, 0.22, 1.0)
    cr.set_line_width(2.6)
    cr.stroke()

    cr.set_line_cap(cairo.LINE_CAP_ROUND)
    cr.move_to(10.0, 10.0)
    cr.line_to(22.0, 22.0)
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.96)
    cr.set_line_width(4.4)
    cr.stroke()

    cr.move_to(10.0, 10.0)
    cr.line_to(22.0, 22.0)
    cr.set_source_rgba(0.95, 0.26, 0.22, 1.0)
    cr.set_line_width(2.4)
    cr.stroke()


def draw_badge_pointer(cr: cairo.Context, kind: str) -> None:
    """Pointer with minimal circular Apple badge (`copy`, `alias`, `help`)."""
    draw_default(cr, 32.0)
    bx, by, br = 22.5, 22.5, 5.8
    cr.arc(bx, by, br + 1.2, 0.0, math.tau)
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.98)
    cr.fill()
    if kind == "copy":
        cr.arc(bx, by, br, 0.0, math.tau)
        cr.set_source_rgba(0.18, 0.80, 0.42, 1.0)
        cr.fill()
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0)
        cr.set_line_width(1.7)
        cr.set_line_cap(cairo.LINE_CAP_ROUND)
        cr.move_to(bx - 2.8, by)
        cr.line_to(bx + 2.8, by)
        cr.move_to(bx, by - 2.8)
        cr.line_to(bx, by + 2.8)
        cr.stroke()
    elif kind == "alias":
        cr.arc(bx, by, br, 0.0, math.tau)
        cr.set_source_rgba(0.08, 0.08, 0.11, 1.0)
        cr.fill()
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0)
        cr.set_line_width(1.5)
        cr.set_line_cap(cairo.LINE_CAP_ROUND)
        cr.move_to(bx - 2.5, by + 2.2)
        cr.line_to(bx + 2.2, by - 2.2)
        cr.move_to(bx - 0.8, by - 2.2)
        cr.line_to(bx + 2.2, by - 2.2)
        cr.line_to(bx + 2.2, by + 0.8)
        cr.stroke()
    else:  # help
        cr.arc(bx, by, br, 0.0, math.tau)
        cr.set_source_rgba(0.08, 0.08, 0.11, 1.0)
        cr.fill()
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0)
        cr.set_line_width(1.5)
        cr.set_line_cap(cairo.LINE_CAP_ROUND)
        cr.arc(bx, by - 1.3, 1.7, math.pi, 0.35 * math.pi)
        cr.line_to(bx, by + 1.0)
        cr.stroke()
        cr.arc(bx, by + 3.0, 0.85, 0.0, math.tau)
        cr.fill()


def draw_spinner_ring(
    cr: cairo.Context, cx: float, cy: float, radius: float, phase: float
) -> None:
    """Apple minimal monochrome 12-tick radial spinner (iOS/macOS activity indicator)."""
    ticks = 12
    cr.set_line_cap(cairo.LINE_CAP_ROUND)
    # Subtle obsidian pill backing for contrast on any surface
    cr.arc(cx, cy, radius + 1.8, 0.0, math.tau)
    cr.set_source_rgba(0.05, 0.05, 0.07, 0.90)
    cr.fill()
    cr.arc(cx, cy, radius + 1.8, 0.0, math.tau)
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.24)
    cr.set_line_width(0.9)
    cr.stroke()

    for i in range(ticks):
        ang = (i / ticks) * math.tau + phase
        # Smooth tail falloff
        rel = (i / ticks)
        alpha = 0.22 + 0.78 * (rel ** 1.8)
        r0 = radius * 0.42
        r1 = radius * 0.88
        cr.move_to(cx + math.cos(ang) * r0, cy + math.sin(ang) * r0)
        cr.line_to(cx + math.cos(ang) * r1, cy + math.sin(ang) * r1)
        cr.set_source_rgba(1.0, 1.0, 1.0, alpha)
        cr.set_line_width(1.35 * (radius / 7.5))
        cr.stroke()


def draw_wait_frame(phase: float) -> Callable[[cairo.Context, float], None]:
    def _draw(cr: cairo.Context, _s: float) -> None:
        draw_spinner_ring(cr, 16.0, 16.0, 8.2, phase)
    return _draw


def draw_progress_frame(phase: float) -> Callable[[cairo.Context, float], None]:
    def _draw(cr: cairo.Context, _s: float) -> None:
        draw_default(cr, 32.0)
        draw_spinner_ring(cr, 22.8, 22.8, 5.4, phase)
    return _draw


# ── XCURSOR BINARY WRITER (pure Python, zero xcursorgen needed) ──────────


def write_xcursor_file(
    out_path: Path,
    frames: list[tuple[int, int, int, int, Image.Image]],
) -> None:
    """
    Writes a valid binary XCursor file.
    `frames` is a list of `(nominal_size, xhot, yhot, delay_ms, pil_rgba_image)`.
    """
    ntoc = len(frames)
    header_and_toc = XCUR_HEADER_SIZE + ntoc * 12

    chunks: list[bytes] = []
    toc_entries: list[tuple[int, int, int]] = []
    offset = header_and_toc

    for nominal, xhot, yhot, delay_ms, img in frames:
        w, h = img.size
        # Premultiplied ARGB32 (little-endian: B, G, R, A) as required by libXcursor
        raw = img.tobytes("raw", "RGBA")
        pixels = bytearray(len(raw))
        for i in range(0, len(raw), 4):
            r, g, b, a = raw[i], raw[i + 1], raw[i + 2], raw[i + 3]
            if a == 255:
                pixels[i] = b
                pixels[i + 1] = g
                pixels[i + 2] = r
                pixels[i + 3] = 255
            elif a == 0:
                pass
            else:
                pixels[i] = (b * a + 127) // 255
                pixels[i + 1] = (g * a + 127) // 255
                pixels[i + 2] = (r * a + 127) // 255
                pixels[i + 3] = a

        chunk_hdr = struct.pack(
            "<IIIIIIIII",
            36,  # image chunk header size
            XCUR_TYPE_IMAGE,
            nominal,
            XCUR_IMAGE_VERSION,
            w,
            h,
            xhot,
            yhot,
            delay_ms,
        )
        chunk = chunk_hdr + bytes(pixels)
        toc_entries.append((XCUR_TYPE_IMAGE, nominal, offset))
        chunks.append(chunk)
        offset += len(chunk)

    with open(out_path, "wb") as f:
        f.write(
            struct.pack(
                "<4sIII",
                XCUR_MAGIC,
                XCUR_HEADER_SIZE,
                XCUR_VERSION,
                ntoc,
            )
        )
        for ctype, subtype, pos in toc_entries:
            f.write(struct.pack("<III", ctype, subtype, pos))
        for chunk in chunks:
            f.write(chunk)


# ── CURSOR DEFINITIONS & STANDARD SYMLINK ALIASES ────────────────────────

STATIC_CURSORS: list[tuple[str, tuple[float, float], Callable[[cairo.Context, float], None], list[str]]] = [
    (
        "default",
        (6.2, 4.2),
        draw_default,
        ["left_ptr", "arrow", "top_left_arrow", "context-menu", "dnd-none"],
    ),
    (
        "pointer",
        (11.6, 4.2),
        draw_pointer_hand,
        ["hand", "hand1", "hand2", "pointing_hand"],
    ),
    (
        "text",
        (16.0, 16.0),
        draw_text,
        ["xterm", "ibeam", "vertical-text"],
    ),
    (
        "crosshair",
        (16.0, 16.0),
        draw_crosshair,
        ["cross", "tcross", "cell", "plus"],
    ),
    (
        "ew-resize",
        (16.0, 16.0),
        lambda cr, _s: draw_double_arrow(cr, 0.0),
        ["sb_h_double_arrow", "h_double_arrow", "size_hor", "col-resize", "split_h", "e-resize", "w-resize", "left_side", "right_side"],
    ),
    (
        "ns-resize",
        (16.0, 16.0),
        lambda cr, _s: draw_double_arrow(cr, math.pi * 0.5),
        ["sb_v_double_arrow", "v_double_arrow", "size_ver", "row-resize", "split_v", "n-resize", "s-resize", "top_side", "bottom_side"],
    ),
    (
        "nwse-resize",
        (16.0, 16.0),
        lambda cr, _s: draw_double_arrow(cr, math.pi * 0.25),
        ["bd_double_arrow", "size_fdiag", "nw-resize", "se-resize", "top_left_corner", "bottom_right_corner"],
    ),
    (
        "nesw-resize",
        (16.0, 16.0),
        lambda cr, _s: draw_double_arrow(cr, -math.pi * 0.25),
        ["fd_double_arrow", "size_bdiag", "ne-resize", "sw-resize", "top_right_corner", "bottom_left_corner"],
    ),
    (
        "move",
        (16.0, 16.0),
        draw_move,
        ["fleur", "all-scroll", "size_all", "dnd-move"],
    ),
    (
        "grab",
        (16.0, 16.0),
        lambda cr, _s: draw_grab(cr, closed=False),
        ["openhand"],
    ),
    (
        "grabbing",
        (16.0, 16.0),
        lambda cr, _s: draw_grab(cr, closed=True),
        ["closedhand"],
    ),
    (
        "not-allowed",
        (16.0, 16.0),
        draw_not_allowed,
        ["no-drop", "crossed_circle", "forbidden", "circle"],
    ),
    (
        "copy",
        (6.2, 4.2),
        lambda cr, _s: draw_badge_pointer(cr, "copy"),
        ["dnd-copy"],
    ),
    (
        "alias",
        (6.2, 4.2),
        lambda cr, _s: draw_badge_pointer(cr, "alias"),
        ["link", "dnd-link"],
    ),
    (
        "help",
        (6.2, 4.2),
        lambda cr, _s: draw_badge_pointer(cr, "help"),
        ["question_arrow", "whats_this", "left_ptr_help"],
    ),
]

ANIMATED_CURSORS: list[tuple[str, tuple[float, float], Callable[[float], Callable[[cairo.Context, float], None]], list[str]]] = [
    ("wait", (16.0, 16.0), draw_wait_frame, ["watch"]),
    ("progress", (6.2, 4.2), draw_progress_frame, ["left_ptr_watch", "half-busy"]),
]


def build_theme(out_root: Path, preview_path: Path | None = None) -> None:
    theme_dir = out_root / THEME_NAME
    cursors_dir = theme_dir / "cursors"
    if theme_dir.exists():
        shutil.rmtree(theme_dir)
    cursors_dir.mkdir(parents=True, exist_ok=True)

    # index.theme + cursor.theme (standard freedesktop / GTK / Qt / XCursor)
    (theme_dir / "index.theme").write_text(
        f"[Icon Theme]\nName={THEME_NAME}\nComment={THEME_COMMENT}\nInherits=hicolor\n",
        encoding="utf-8",
    )
    (theme_dir / "cursor.theme").write_text(
        f"[Icon Theme]\nName={THEME_NAME}\n",
        encoding="utf-8",
    )

    preview_tiles: list[tuple[str, Image.Image]] = []

    # 1. Static cursors
    for name, (hx, hy), draw_fn, aliases in STATIC_CURSORS:
        frames = []
        for sz in SIZES:
            img = render_with_shadow(sz, draw_fn)
            xhot = int(round(hx * sz / 32.0))
            yhot = int(round(hy * sz / 32.0))
            frames.append((sz, xhot, yhot, 0, img))
            if sz == 48:
                preview_tiles.append((name, img))
        write_xcursor_file(cursors_dir / name, frames)
        for alias in aliases:
            link = cursors_dir / alias
            if not link.exists():
                os.symlink(name, link)

    # 2. Animated cursors (12 crisp frames @ 65ms = smooth Apple activity spinner)
    num_frames = 12
    for name, (hx, hy), frame_fn, aliases in ANIMATED_CURSORS:
        frames = []
        for sz in SIZES:
            xhot = int(round(hx * sz / 32.0))
            yhot = int(round(hy * sz / 32.0))
            for f_idx in range(num_frames):
                phase = (f_idx / num_frames) * math.tau
                img = render_with_shadow(sz, frame_fn(phase))
                frames.append((sz, xhot, yhot, 65, img))
                if sz == 48 and f_idx == 0:
                    preview_tiles.append((name, img))
        write_xcursor_file(cursors_dir / name, frames)
        for alias in aliases:
            link = cursors_dir / alias
            if not link.exists():
                os.symlink(name, link)

    # 3. Also compile native Hyprcursor pack (`hyprcursors/` + `manifest.hl`) if `hyprcursor-util` exists
    if shutil.which("hyprcursor-util"):
        tmp_extract = out_root / "_tmp_hyprcursor_src"
        tmp_compiled = out_root / "_tmp_hyprcursor_out"
        for d in (tmp_extract, tmp_compiled):
            if d.exists():
                shutil.rmtree(d)
        res = subprocess.run(
            ["hyprcursor-util", "--extract", str(theme_dir), "--output", str(tmp_extract)],
            capture_output=True,
            text=True,
        )
        extracted_dir = tmp_extract / f"extracted_{THEME_NAME}"
        if res.returncode == 0 and extracted_dir.is_dir():
            # Fix manifest name
            manifest = extracted_dir / "manifest.hl"
            if manifest.is_file():
                txt = manifest.read_text(encoding="utf-8")
                txt = txt.replace("Extracted Theme", THEME_NAME)
                manifest.write_text(txt, encoding="utf-8")
            res2 = subprocess.run(
                ["hyprcursor-util", "--create", str(extracted_dir), "--output", str(tmp_compiled)],
                capture_output=True,
                text=True,
            )
            compiled_dir = tmp_compiled / f"theme_{THEME_NAME}"
            if res2.returncode == 0 and (compiled_dir / "hyprcursors").is_dir():
                shutil.copytree(compiled_dir / "hyprcursors", theme_dir / "hyprcursors")
                if (compiled_dir / "manifest.hl").is_file():
                    shutil.copy2(compiled_dir / "manifest.hl", theme_dir / "manifest.hl")
        for d in (tmp_extract, tmp_compiled):
            if d.exists():
                shutil.rmtree(d)

    # 4. Optional preview contact sheet on split AMOLED-black / light-gray backdrop
    if preview_path is not None:
        cols = 6
        rows = math.ceil(len(preview_tiles) / cols)
        cell = 88
        sheet = Image.new("RGBA", (cols * cell, rows * cell), (10, 10, 14, 255))
        # Subtle right-half light strip on each cell to verify contrast on both dark & light!
        for idx, (_name, img) in enumerate(preview_tiles):
            r, c = divmod(idx, cols)
            x0, y0 = c * cell, r * cell
            light = Image.new("RGBA", (cell // 2, cell), (235, 237, 242, 255))
            sheet.paste(light, (x0 + cell // 2, y0))
            sheet.alpha_composite(img, (x0 + (cell - img.width) // 2, y0 + (cell - img.height) // 2))
        preview_path.parent.mkdir(parents=True, exist_ok=True)
        sheet.save(preview_path)

    print(f"Built {THEME_NAME} at {theme_dir} ({len(STATIC_CURSORS) + len(ANIMATED_CURSORS)} cursors, sizes={SIZES})")


if __name__ == "__main__":
    dest = Path(sys.argv[1]) if len(sys.argv) > 1 else Path.home() / ".local/share/icons"
    preview = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    build_theme(dest, preview)
