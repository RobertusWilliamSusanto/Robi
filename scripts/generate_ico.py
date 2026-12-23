#!/usr/bin/env python3
"""Generates assets/robi.ico with zero third-party dependencies.

Produces 32-bit BGRA BMP DIB frames at 16x16, 24x24, 32x32, 48x48 and
a PNG-compressed frame at 256x256 for maximum windres/rc.exe/Explorer support.
"""

from __future__ import annotations

import math
import pathlib
import struct
import zlib

OUT_PATH = pathlib.Path(__file__).resolve().parent.parent / "assets" / "robi.ico"

# Exact palette from assets/icon.svg
BG_FILL = (0x10, 0x10, 0x14)
RIM_COLOR = (0x2E, 0x2E, 0x36)
EYE_COLOR = (0xF4, 0xF4, 0xF6)


def sd_rounded_box(px: float, py: float, cx: float, cy: float, hw: float, hh: float, r: float) -> float:
    dx = abs(px - cx) - (hw - r)
    dy = abs(py - cy) - (hh - r)
    qx = max(dx, 0.0)
    qy = max(dy, 0.0)
    return math.hypot(qx, qy) + min(max(dx, dy), 0.0) - r


def clamp01(v: float) -> float:
    return 0.0 if v < 0.0 else (1.0 if v > 1.0 else v)


def blend_over(dst: tuple[float, float, float, float], src: tuple[float, float, float, float]) -> tuple[float, float, float, float]:
    sr, sg, sb, sa = src
    dr, dg, db, da = dst
    out_a = sa + da * (1.0 - sa)
    if out_a <= 1e-8:
        return (0.0, 0.0, 0.0, 0.0)
    out_r = (sr * sa + dr * da * (1.0 - sa)) / out_a
    out_g = (sg * sa + dg * da * (1.0 - sa)) / out_a
    out_b = (sb * sa + db * da * (1.0 - sa)) / out_a
    return (out_r, out_g, out_b, out_a)


def sample_icon_svg(x: float, y: float) -> tuple[float, float, float, float]:
    """Evaluates assets/icon.svg in 512x512 coordinate space."""
    # Pill: rect(48, 136, 416, 240, rx=120), stroke-width=10 centered on edge
    d_pill = sd_rounded_box(x, y, 256.0, 256.0, 208.0, 120.0, 120.0)
    col = (0.0, 0.0, 0.0, 0.0)

    # Outer edge of stroke extends +5px from rect path; fill inside d <= 0.
    fill_a = clamp01(0.5 - d_pill / 1.5)
    if fill_a > 0.0:
        col = blend_over(col, (BG_FILL[0] / 255.0, BG_FILL[1] / 255.0, BG_FILL[2] / 255.0, fill_a))

    rim_d = abs(d_pill) - 5.0
    rim_a = clamp01(0.5 - rim_d / 1.5)
    if rim_a > 0.0:
        col = blend_over(col, (RIM_COLOR[0] / 255.0, RIM_COLOR[1] / 255.0, RIM_COLOR[2] / 255.0, rim_a))

    # Eyes: left rect(166, 204, 52, 104, rx=26), right rect(294, 204, 52, 104, rx=26)
    d_left = sd_rounded_box(x, y, 192.0, 256.0, 26.0, 52.0, 26.0)
    d_right = sd_rounded_box(x, y, 320.0, 256.0, 26.0, 52.0, 26.0)
    d_eye = min(d_left, d_right)
    eye_a = clamp01(0.5 - d_eye / 1.5)
    if eye_a > 0.0:
        col = blend_over(col, (EYE_COLOR[0] / 255.0, EYE_COLOR[1] / 255.0, EYE_COLOR[2] / 255.0, eye_a))

    return col


def render_supersampled(size: int, samples: int = 4) -> list[tuple[int, int, int, int]]:
    out: list[tuple[int, int, int, int]] = []
    inv_s = 512.0 / size
    step = 1.0 / samples
    norm = 1.0 / (samples * samples)
    for py in range(size):
        for px in range(size):
            r_sum = g_sum = b_sum = a_sum = 0.0
            for sy in range(samples):
                y = (py + (sy + 0.5) * step) * inv_s
                for sx in range(samples):
                    x = (px + (sx + 0.5) * step) * inv_s
                    r, g, b, a = sample_icon_svg(x, y)
                    r_sum += r * a
                    g_sum += g * a
                    b_sum += b * a
                    a_sum += a
            a_avg = a_sum * norm
            if a_avg <= 1e-6:
                out.append((0, 0, 0, 0))
            else:
                r_avg = (r_sum * norm) / a_avg
                g_avg = (g_sum * norm) / a_avg
                b_avg = (b_sum * norm) / a_avg
                out.append((
                    round(clamp01(r_avg) * 255),
                    round(clamp01(g_avg) * 255),
                    round(clamp01(b_avg) * 255),
                    round(clamp01(a_avg) * 255),
                ))
    return out


def render_16x16_pixel_grid() -> list[tuple[int, int, int, int]]:
    """Pixel-grid tuned 16x16 frame: 14x10 centered dark pill, 1px rim, 2x4 eyes."""
    size = 16
    out = [(0, 0, 0, 0)] * (size * size)
    # Pill spans x in [1..14], y in [3..12] (14x10).
    for y in range(3, 13):
        for x in range(1, 15):
            corner = (x in (1, 14) and y in (3, 12))
            if corner:
                continue
            on_rim = (
                y in (3, 12)
                or x in (1, 14)
                or (x in (2, 13) and y in (4, 11))
            )
            color = RIM_COLOR if on_rim else BG_FILL
            alpha = 200 if (x in (1, 14) and y in (4, 11)) or (x in (2, 13) and y in (3, 12)) else 255
            out[y * size + x] = (color[0], color[1], color[2], alpha)

    # Crisp 2x4 eyes separated by 2px gap: x=[5,6] and x=[9,10], y=[6..9].
    for y in range(6, 10):
        for x in (5, 6, 9, 10):
            out[y * size + x] = (EYE_COLOR[0], EYE_COLOR[1], EYE_COLOR[2], 255)
    return out


def encode_dib_frame(size: int, rgba: list[tuple[int, int, int, int]]) -> bytes:
    header = struct.pack(
        "<IIIHHIIIIII",
        40,            # biSize
        size,          # biWidth
        size * 2,      # biHeight (XOR + AND mask)
        1,             # biPlanes
        32,            # biBitCount
        0,             # biCompression (BI_RGB)
        size * size * 4,
        0,
        0,
        0,
        0,
    )
    xor_rows = bytearray()
    mask_stride = ((size + 31) // 32) * 4
    and_rows = bytearray()

    for y in range(size - 1, -1, -1):
        row_mask = bytearray(mask_stride)
        for x in range(size):
            r, g, b, a = rgba[y * size + x]
            xor_rows.extend((b, g, r, a))
            if a < 128:
                row_mask[x // 8] |= 0x80 >> (x % 8)
        and_rows.extend(row_mask)

    return header + bytes(xor_rows) + bytes(and_rows)


def png_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def encode_png_frame(size: int, rgba: list[tuple[int, int, int, int]]) -> bytes:
    raw = bytearray()
    for y in range(size):
        raw.append(0)  # Filter type 0 (None)
        row_start = y * size
        for x in range(size):
            r, g, b, a = rgba[row_start + x]
            raw.extend((r, g, b, a))

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=9)
    return (
        b"\x89PNG\r\n\x1a\n"
        + png_chunk(b"IHDR", ihdr)
        + png_chunk(b"IDAT", idat)
        + png_chunk(b"IEND", b"")
    )


def main() -> None:
    frames: list[tuple[int, bytes]] = [
        (16, encode_dib_frame(16, render_16x16_pixel_grid())),
        (24, encode_dib_frame(24, render_supersampled(24, samples=4))),
        (32, encode_dib_frame(32, render_supersampled(32, samples=4))),
        (48, encode_dib_frame(48, render_supersampled(48, samples=4))),
        (256, encode_png_frame(256, render_supersampled(256, samples=2))),
    ]

    ico_header = struct.pack("<HHH", 0, 1, len(frames))
    offset = 6 + 16 * len(frames)
    entries = bytearray()
    payload = bytearray()

    for size, blob in frames:
        dim = 0 if size >= 256 else size
        entries.extend(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(blob), offset))
        payload.extend(blob)
        offset += len(blob)

    OUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    OUT_PATH.write_bytes(ico_header + bytes(entries) + bytes(payload))
    print(f"Wrote {OUT_PATH} ({OUT_PATH.stat().st_size} bytes, {len(frames)} frames)")


if __name__ == "__main__":
    main()
