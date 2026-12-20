#!/usr/bin/env python3
"""Generate a clean, minimal dark gradient PNG wallpaper using only Python stdlib."""

import os
import struct
import sys
import zlib


def make_chunk(chunk_type: bytes, data: bytes) -> bytes:
    crc = zlib.crc32(chunk_type + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + chunk_type + data + struct.pack(">I", crc)


def generate_wallpaper(output_path: str, width: int = 1920, height: int = 1080) -> None:
    # Smooth modern dark slate gradient: #141622 -> #1e1e2e -> #262940
    top = (0x14, 0x16, 0x22)
    mid = (0x1E, 0x1E, 0x2E)
    bot = (0x26, 0x29, 0x40)

    rows = bytearray()
    half = max(1, height // 2)
    for y in range(height):
        if y < half:
            t = y / half
            c0, c1 = top, mid
        else:
            t = (y - half) / max(1, height - half - 1)
            c0, c1 = mid, bot
        r = int(round(c0[0] + (c1[0] - c0[0]) * t))
        g = int(round(c0[1] + (c1[1] - c0[1]) * t))
        b = int(round(c0[2] + (c1[2] - c0[2]) * t))
        # PNG filter type 0 (None) + solid scanline -> compresses to a few kilobytes
        rows.append(0)
        rows.extend(bytes((r, g, b)) * width)

    raw_png = bytearray(b"\x89PNG\r\n\x1a\n")
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    raw_png.extend(make_chunk(b"IHDR", ihdr))
    raw_png.extend(make_chunk(b"IDAT", zlib.compress(bytes(rows), level=9)))
    raw_png.extend(make_chunk(b"IEND", b""))

    os.makedirs(os.path.dirname(os.path.abspath(output_path)), exist_ok=True)
    with open(output_path, "wb") as fh:
        fh.write(raw_png)


if __name__ == "__main__":
    target = sys.argv[1] if len(sys.argv) > 1 else "safebox-wallpaper.png"
    generate_wallpaper(target)
