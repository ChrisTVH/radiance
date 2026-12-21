#!/usr/bin/env python3
"""Build the Radiance notification icons as a 64 px RGBA atlas.

Run from any directory with Python 3 and Pillow. Pass --check to verify the
tracked atlas without writing it. Pillow is not needed to build or run Radiance.
"""

import argparse
from pathlib import Path

ASSETS = Path(__file__).resolve().parents[2] / "crates" / "desktop" / "assets"
SIDE = 64
SUPERSAMPLE = 6
ARTBOARD = 100
CENTER = 73
INK = "#1F1921"
HALO = "#2B242B"

# Order matches NotificationKind::ALL.
VARIANTS = [
    ("completed", "#A5D5BA"),
    ("network", "#EFA7A4"),
    ("restart", "#A8CCDF"),
    ("link", "#EFCC90"),
    ("start", "#C1A3F6"),
]


def render(base, variant, accent):
    from PIL import Image, ImageDraw

    scale = SUPERSAMPLE
    art = Image.new("RGBA", (ARTBOARD * scale,) * 2)
    art.alpha_composite(base, (2 * scale, 2 * scale))
    draw = ImageDraw.Draw(art)

    def bounds(x1, y1, x2, y2):
        return (
            (CENTER + x1) * scale,
            (CENTER + y1) * scale,
            (CENTER + x2) * scale - 1,
            (CENTER + y2) * scale - 1,
        )

    def line(points, width=3, colour=INK):
        pixels = [((CENTER + x) * scale, (CENTER + y) * scale) for x, y in points]
        draw.line(pixels, fill=colour, width=width * scale, joint="curve")
        radius = width * scale / 2
        for x, y in (pixels[0], pixels[-1]):
            draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill=colour)

    draw.ellipse(bounds(-23, -23, 23, 23), fill=HALO)
    draw.ellipse(bounds(-19, -19, 19, 19), fill=accent)
    if variant == "completed":
        line([(-8, 1), (-2, 7), (9, -6)])
    elif variant == "network":
        draw.arc(bounds(-13, -6, 13, 17), 207, 333, fill=INK, width=2 * scale)
        draw.arc(bounds(-8, -1, 8, 12), 208, 332, fill=INK, width=2 * scale)
        draw.ellipse(bounds(-2, 7, 2, 11), fill=INK)
        line([(-10, -11), (11, 9)], 5, accent)
        line([(-10, -11), (11, 9)], 2)
    elif variant == "restart":
        draw.arc(bounds(-9, -9, 9, 9), 25, 321, fill=INK, width=3 * scale)
        line([(9, -11), (10, -5), (4, -5)])
    elif variant == "link":
        draw.rounded_rectangle(bounds(-10, -4, 1, 4), radius=4 * scale, outline=INK, width=2 * scale)
        draw.rounded_rectangle(bounds(-1, -4, 10, 4), radius=4 * scale, outline=INK, width=2 * scale)
        line([(-4, 0), (4, 0)], 2)
    elif variant == "start":
        draw.polygon(
            [((CENTER + x) * scale, (CENTER + y) * scale) for x, y in [(-6, -9), (10, 0), (-6, 9)]],
            fill=INK,
        )
    else:
        raise ValueError(f"Unknown variant: {variant}")
    return art.resize((SIDE,) * 2, Image.Resampling.LANCZOS).tobytes()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify the atlas without writing it")
    args = parser.parse_args()

    from PIL import Image

    base = Image.frombytes("RGBA", (128, 128), (ASSETS / "branding" / "radiance.rgba").read_bytes()).resize(
        (86 * SUPERSAMPLE,) * 2, Image.Resampling.LANCZOS
    )
    data = b"".join(render(base, variant, accent) for variant, accent in VARIANTS)
    atlas = ASSETS / "notifications" / "notification-badges.rgba"
    if args.check:
        if not atlas.is_file() or atlas.read_bytes() != data:
            parser.exit(1, "The notification icon atlas must be regenerated.\n")
    else:
        atlas.parent.mkdir(parents=True, exist_ok=True)
        atlas.write_bytes(data)


if __name__ == "__main__":
    main()
