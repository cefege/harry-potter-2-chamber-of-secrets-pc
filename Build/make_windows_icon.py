#!/usr/bin/env python3
"""Builds the Windows icon (Build/windows/AppIcon.ico) from the macOS app icon artwork.

Build/make_app_icon.py draws the original artwork (no game assets) into
Build/macos/AppIcon.png. This script crops that 1024x1024 image to its tile,
resizes it with macOS `sips` and packs the standard Windows sizes into one .ico:
32-bit DIB entries up to 128 px and a PNG entry at 256 px. The installer
(Build/windows/HarryPotter2.iss) and the game executable's resources use the
checked-in result, so builds need neither this script nor `sips`.

    python3 Build/make_windows_icon.py   # writes Build/windows/AppIcon.ico
"""
from __future__ import annotations

import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SOURCE = ROOT / "macos" / "AppIcon.png"
OUTPUT = ROOT / "windows" / "AppIcon.ico"
SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
# make_app_icon.py insets the tile by 9.8% per side for macOS; keep a small
# margin for its drop shadow and let Windows' small sizes use the tile itself.
CROP = 860


def decode_png(data: bytes) -> tuple[int, int, list[bytes]]:
    """Returns width, height and unfiltered 8-bit RGBA rows of a non-interlaced PNG."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG file")
    position, idat, header = 8, bytearray(), None
    while position < len(data):
        (length,) = struct.unpack(">I", data[position:position + 4])
        kind = data[position + 4:position + 8]
        body = data[position + 8:position + 8 + length]
        position += 12 + length
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    if header is None:
        raise ValueError("PNG has no IHDR")
    width, height, depth, colour, _, _, interlace = header
    if depth != 8 or colour not in (2, 6) or interlace != 0:
        raise ValueError(f"unsupported PNG layout: depth {depth}, colour {colour}, interlace {interlace}")
    channels = 4 if colour == 6 else 3
    stride = width * channels
    raw = zlib.decompress(bytes(idat))
    rows: list[bytes] = []
    previous = bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind, line = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for x in range(stride):
            left = line[x - channels] if x >= channels else 0
            up = previous[x]
            upper_left = previous[x - channels] if x >= channels else 0
            if kind == 1:
                line[x] = (line[x] + left) & 0xFF
            elif kind == 2:
                line[x] = (line[x] + up) & 0xFF
            elif kind == 3:
                line[x] = (line[x] + ((left + up) >> 1)) & 0xFF
            elif kind == 4:
                estimate = left + up - upper_left
                pa, pb, pc = abs(estimate - left), abs(estimate - up), abs(estimate - upper_left)
                predictor = left if pa <= pb and pa <= pc else up if pb <= pc else upper_left
                line[x] = (line[x] + predictor) & 0xFF
            elif kind != 0:
                raise ValueError(f"unsupported PNG filter {kind}")
        previous = line
        if channels == 3:
            line = bytearray(b"".join(bytes(line[i:i + 3]) + b"\xff" for i in range(0, stride, 3)))
        rows.append(bytes(line))
    return width, height, rows


def dib_entry(size: int, rows: list[bytes]) -> bytes:
    """A 32-bit BGRA bitmap with its 1-bit transparency mask, bottom-up."""
    pixels = bytearray()
    for row in reversed(rows):
        for x in range(size):
            red, green, blue, alpha = row[4 * x:4 * x + 4]
            pixels += bytes((blue, green, red, alpha))
    mask_stride = ((size + 31) // 32) * 4
    mask = bytearray()
    for row in reversed(rows):
        line = bytearray(mask_stride)
        for x in range(size):
            if row[4 * x + 3] == 0:
                line[x // 8] |= 0x80 >> (x % 8)
        mask += line
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, len(pixels) + len(mask), 0, 0, 0, 0)
    return header + bytes(pixels) + bytes(mask)


def main() -> int:
    if not SOURCE.is_file():
        print(f"missing {SOURCE}; run Build/make_app_icon.py first", file=sys.stderr)
        return 1
    images: list[tuple[int, bytes]] = []
    with tempfile.TemporaryDirectory() as work:
        cropped = Path(work) / "tile.png"
        subprocess.run(["sips", "-c", str(CROP), str(CROP), str(SOURCE), "--out", str(cropped)],
                       check=True, capture_output=True)
        for size in SIZES:
            resized = Path(work) / f"icon-{size}.png"
            subprocess.run(["sips", "-z", str(size), str(size), str(cropped), "--out", str(resized)],
                           check=True, capture_output=True)
            data = resized.read_bytes()
            width, height, rows = decode_png(data)
            if (width, height) != (size, size):
                raise ValueError(f"sips produced {width}x{height} for {size}")
            images.append((size, data if size == 256 else dib_entry(size, rows)))
    directory = struct.pack("<HHH", 0, 1, len(images))
    offset = len(directory) + 16 * len(images)
    entries, payload = bytearray(), bytearray()
    for size, data in images:
        entries += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset + len(payload))
        payload += data
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_bytes(directory + bytes(entries) + bytes(payload))
    print(OUTPUT)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
