#!/usr/bin/env python3
"""Builds the Windows executable icon from the macOS app icon artwork.

    python3 crates/hp2-game/windows/make_icon.py   # writes crates/hp2-game/windows/hp2_game.ico

The source is Build/macos/AppIcon.png (original artwork drawn by Build/make_app_icon.py). Each
size is resampled with macOS `sips` and stored as a PNG image inside the .ico, which Windows
Vista and later read at every size. Uses only the standard library plus `sips`, so it runs on
any Mac without extra packages. `crates/hp2-game/build.rs` embeds the result; rerun this only
when the artwork changes, and commit the .ico.
"""
import struct
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SOURCE = HERE.parents[2] / "Build" / "macos" / "AppIcon.png"
OUTPUT = HERE / "hp2_game.ico"
# Explorer, the taskbar, Alt+Tab and the title bar at 100-200% display scaling.
SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)


def png_at(size: int, scratch: Path) -> bytes:
    out = scratch / f"icon-{size}.png"
    subprocess.run(
        ["sips", "--resampleHeightWidth", str(size), str(size), str(SOURCE), "--out", str(out)],
        check=True,
        stdout=subprocess.DEVNULL,
    )
    data = out.read_bytes()
    width, height = struct.unpack(">II", data[16:24])
    if data[:8] != b"\x89PNG\r\n\x1a\n" or (width, height) != (size, size):
        raise SystemExit(f"sips produced an unexpected image for {size}x{size}")
    return data


def main() -> None:
    with tempfile.TemporaryDirectory() as scratch:
        images = [png_at(size, Path(scratch)) for size in SIZES]
    header = struct.pack("<HHH", 0, 1, len(images))
    offset = len(header) + 16 * len(images)
    directory = b""
    for size, image in zip(SIZES, images):
        # Width and height 0 mean 256; colour count 0, one plane, 32 bits per pixel.
        edge = 0 if size == 256 else size
        directory += struct.pack("<BBBBHHII", edge, edge, 0, 0, 1, 32, len(image), offset)
        offset += len(image)
    OUTPUT.write_bytes(header + directory + b"".join(images))
    print(f"wrote {OUTPUT} ({OUTPUT.stat().st_size} bytes, sizes {', '.join(map(str, SIZES))})")


if __name__ == "__main__":
    main()
