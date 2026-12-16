#!/usr/bin/env python3
"""Build the rounded macOS app icon from the square Velocity source art."""

from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
ICONS = ROOT / "src-tauri" / "icons"
SOURCE = ICONS / "icon-source.png"
MASTER = ICONS / "icon-macos.png"
ICNS = ICONS / "icon.icns"

CANVAS = 1024
# Match the visual weight of other macOS Dock icons.
INSET = 88
# Keep the V and star inside the rounded shape.
ART_SCALE = 0.82
SUPERELLIPSE = 5.0
HI = 4


def squircle_mask(size: int) -> Image.Image:
    hi = size * HI
    inset = INSET * size / CANVAS
    side = size - (inset * 2)
    cx = cy = (size * HI) / 2
    radius = (side * HI) / 2
    mask = Image.new("L", (hi, hi), 0)
    pixels = mask.load()
    for y in range(hi):
        ny = abs((y + 0.5) - cy) / radius
        ny_n = ny**SUPERELLIPSE
        if ny_n > 1:
            continue
        for x in range(hi):
            nx = abs((x + 0.5) - cx) / radius
            if nx**SUPERELLIPSE + ny_n <= 1:
                pixels[x, y] = 255
    return mask.resize((size, size), Image.Resampling.LANCZOS)


def macos_icon(size: int = CANVAS) -> Image.Image:
    source = Image.open(SOURCE).convert("RGBA")
    art_size = max(1, round(size * ART_SCALE))
    art = source.resize((art_size, art_size), Image.Resampling.LANCZOS)
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 255))
    offset = ((size - art_size) // 2, (size - art_size) // 2)
    canvas.paste(art, offset, art)
    canvas.putalpha(squircle_mask(size))
    return canvas


def write_icns(master: Image.Image) -> None:
    work = ICONS / ".icon-macos.iconset"
    if work.exists():
        shutil.rmtree(work)
    work.mkdir()
    sizes = {
        "icon_16x16.png": 16,
        "icon_16x16@2x.png": 32,
        "icon_32x32.png": 32,
        "icon_32x32@2x.png": 64,
        "icon_128x128.png": 128,
        "icon_128x128@2x.png": 256,
        "icon_256x256.png": 256,
        "icon_256x256@2x.png": 512,
        "icon_512x512.png": 512,
        "icon_512x512@2x.png": 1024,
    }
    for name, size in sizes.items():
        frame = master if size == CANVAS else master.resize((size, size), Image.Resampling.LANCZOS)
        frame.save(work / name)
    subprocess.check_call(["iconutil", "-c", "icns", str(work), "-o", str(ICNS)])
    shutil.rmtree(work)


def main() -> int:
    if not SOURCE.is_file():
        print(f"missing {SOURCE}", file=sys.stderr)
        return 1
    master = macos_icon()
    master.save(MASTER)
    write_icns(master)
    print(f"wrote {MASTER}")
    print(f"wrote {ICNS}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
