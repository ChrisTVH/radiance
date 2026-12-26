# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

"""Build the Radiance notification icons as a 64 px RGBA atlas.

Run from any directory with Python 3 and Pillow. Pass --check to verify the
tracked atlas without writing it. Pillow is not needed to build or run Radiance.
"""

from __future__ import annotations

import argparse
from math import acos, atan2, ceil, cos, degrees, hypot, radians, sin, sqrt
from pathlib import Path
from typing import TYPE_CHECKING

from .raster import resize

if TYPE_CHECKING:
    from PIL.Image import Image as PILImage

Coordinate = tuple[float, float]

ASSETS = Path(__file__).resolve().parents[4] / "crates" / "desktop" / "assets"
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


def render(base: PILImage, variant: str, accent: str) -> bytes:
    """Rasterize one badge with the established supersampling."""
    from PIL import Image, ImageDraw

    scale = SUPERSAMPLE
    art = Image.new("RGBA", (ARTBOARD * scale, ARTBOARD * scale))
    art.alpha_composite(base, (2 * scale, 2 * scale))
    draw = ImageDraw.Draw(art)

    def bounds(x1: float, y1: float, x2: float, y2: float) -> tuple[float, float, float, float]:
        return (
            (CENTER + x1) * scale,
            (CENTER + y1) * scale,
            (CENTER + x2) * scale - 1,
            (CENTER + y2) * scale - 1,
        )

    # Use a centered 24-unit icon grid and the same two-unit rounded
    # stroke as the desktop glyphs, scaled inside the colored badge.
    glyph_scale = 1.32

    def point(x: float, y: float) -> Coordinate:
        return (
            (CENTER + (x - 12) * glyph_scale) * scale,
            (CENTER + (y - 12) * glyph_scale) * scale,
        )

    def line(points: list[Coordinate], width: float = 2, colour: str = INK) -> None:
        pixels = [point(x, y) for x, y in points]
        diameter = width * glyph_scale * scale
        draw.line(pixels, fill=colour, width=round(diameter), joint="curve")
        radius = diameter / 2
        for x, y in (pixels[0], pixels[-1]):
            draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill=colour)

    def arc(x: float, y: float, radius: float, start: float, sweep: float) -> list[Coordinate]:
        segments = max(1, ceil(abs(sweep) / 8))
        return [
            (
                x + radius * cos(radians(start + sweep * i / segments)),
                y + radius * sin(radians(start + sweep * i / segments)),
            )
            for i in range(segments + 1)
        ]

    def diagonal(points: list[Coordinate]) -> list[Coordinate]:
        return [(12 + (x + y - 24) / sqrt(2), 12 + (y - x) / sqrt(2)) for x, y in points]

    draw.ellipse(bounds(-23, -23, 23, 23), fill=HALO)
    draw.ellipse(bounds(-19, -19, 19, 19), fill=accent)
    if variant == "completed":
        line([(5, 12), (10, 17), (19, 7)])
    elif variant == "network":
        line(arc(12, 19, 11, 220, 100))
        line(arc(12, 19, 6, 220, 100))
        px, py = point(12, 19)
        radius = glyph_scale * scale
        draw.ellipse((px - radius, py - radius, px + radius, py + radius), fill=INK)
        line([(4, 4), (20, 20)], 4.5, accent)
        line([(4, 4), (20, 20)])
    elif variant == "restart":
        # Continue along a tangent into the arrowhead, without a kink at the join.
        tangent = atan2(-3, 7) - acos(7.5 / hypot(7, 3))
        line([*arc(12, 12, 7.5, 50, 310 + degrees(tangent)), (19, 9)])
        line([(19, 3.5), (19, 9), (13.5, 9)])
    elif variant == "link":
        line(diagonal([(9, 8), *arc(6, 12, 4, -90, -180), (9, 16)]))
        line(diagonal([(15, 8), *arc(18, 12, 4, -90, 180), (15, 16)]))
        line(diagonal([(8, 12), (16, 12)]))
    elif variant == "start":
        line([(7, 5), (18, 12), (7, 19), (7, 5)])
    else:
        msg = f"Unknown variant: {variant}"
        raise ValueError(msg)
    return resize(art, (SIDE, SIDE), Image.Resampling.LANCZOS).tobytes()


def main() -> None:
    """Generate or verify the tracked notification badge atlas."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify the atlas without writing it",
    )
    args = parser.parse_args()

    from PIL import Image

    base = resize(
        Image.frombytes("RGBA", (128, 128), (ASSETS / "branding" / "radiance.rgba").read_bytes()),
        (86 * SUPERSAMPLE, 86 * SUPERSAMPLE),
        Image.Resampling.LANCZOS,
    )
    data = b"".join(render(base, variant, accent) for variant, accent in VARIANTS)
    atlas = ASSETS / "notifications" / "notification-badges.rgba"
    if args.check:
        if not atlas.is_file() or atlas.read_bytes() != data:
            parser.exit(1, "The notification icon atlas must be regenerated.\n")
    else:
        atlas.parent.mkdir(parents=True, exist_ok=True)
        atlas.write_bytes(data)
