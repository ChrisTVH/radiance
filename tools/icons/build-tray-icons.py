#!/usr/bin/env python3
"""Rasterize the Radiance tray vectors at the exact panel sizes (Gio/Rsvg and Pillow)."""
import argparse
import io
from pathlib import Path

SIZES = (16, 22, 24)
COLORS = (None, "#85D8B2", "#F5918D", "#86B6FF", "#F2C46D", "#B697E5")
ASSET = Path(__file__).resolve().parents[2] / "crates/desktop/assets/tray-icons.rgba"


def pixels(size, indicator):
    import cairo
    import gi
    from PIL import Image

    gi.require_version("Rsvg", "2.0")
    from gi.repository import Rsvg

    small = size == 16
    units = 16 if small else 24
    stroke = 2 if small else 2.5
    path = (
        "M8 3V9 M5 6L8 9 11 6 M3 10V12A1 1 0 0 0 4 13H12A1 1 0 0 0 13 12V10"
        if small
        else "M12 4V13.5 M8 9.5L12 13.5 16 9.5 M4 15V18A2 2 0 0 0 6 20H18A2 2 0 0 0 20 18V15"
    )
    x, y, r = (13.5, 2.7, 1.7) if small else (19.7, 4.7, 2.55)
    dot = f'<circle cx="{x}" cy="{y}" r="{r}" fill="{indicator}"/>' if indicator else ""
    # A thin dark contour preserves contrast on light panels. The offset
    # keeps the indicator separate from the download arrow at every size.
    svg = f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {units} {units}">
        <path d="{path}" fill="none" stroke="#292D37" stroke-width="{stroke + 0.6}" stroke-linecap="round" stroke-linejoin="round"/>
        <path d="{path}" fill="none" stroke="#8BB0C0" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/>
        {dot}
    </svg>'''
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    viewport = Rsvg.Rectangle()
    viewport.x = viewport.y = 0
    viewport.width = viewport.height = size
    if not Rsvg.Handle.new_from_data(svg.encode()).render_document(cairo.Context(surface), viewport):
        raise RuntimeError("could not rasterize the tray icon")
    blob = io.BytesIO()
    surface.write_to_png(blob)
    blob.seek(0)
    with Image.open(blob) as image:
        return image.convert("RGBA").tobytes()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify the atlas without writing it")
    args = parser.parse_args()
    data = b"".join(pixels(size, state) for state in COLORS for size in SIZES)
    if args.check:
        if ASSET.read_bytes() != data:
            parser.error("tray icon atlas is out of date")
    else:
        ASSET.write_bytes(data)


if __name__ == "__main__":
    main()
