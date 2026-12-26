# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

"""Rasterize the Radiance tray vectors at the exact panel sizes (Gio/Rsvg and Pillow)."""

from __future__ import annotations

import argparse
import io
from importlib import import_module
from math import sqrt
from pathlib import Path
from typing import TYPE_CHECKING, Protocol, cast

from .raster import resize

if TYPE_CHECKING:
    import cairo

SIZES = (16, 22, 24)
SMALL_SIZE = SIZES[0]
TURN_FRAMES = 15
COLORS = (None, "#85D8B2", "#F5918D", "#86B6FF", "#F2C46D", "#B697E5")
TURN_CENTER = 12
TURN_RADIUS = 8.25
ASSET = Path(__file__).resolve().parents[4] / "crates/desktop/assets/tray/tray-icons.rgba"


class _Gi(Protocol):
    def require_version(self, namespace: str, version: str) -> None: ...


class _Rectangle(Protocol):
    x: float
    y: float
    width: float
    height: float


class _Handle(Protocol):
    def render_document(
        self, context: cairo.Context[cairo.ImageSurface], viewport: _Rectangle
    ) -> bool: ...


class _HandleFactory(Protocol):
    def new_from_data(self, data: bytes) -> _Handle: ...


class _Rsvg(Protocol):
    Handle: _HandleFactory

    def Rectangle(self) -> _Rectangle: ...  # noqa: N802 - the GI constructor is capitalized.


def pixels(size: int, indicator: str | None, frame: int | None) -> bytes:
    """Render one tray state at the requested panel size."""
    import cairo
    from PIL import Image

    # GI loads symbols from the installed typelib dynamically. These narrow
    # protocols describe only the librsvg methods this renderer actually calls.
    gi = cast("_Gi", import_module("gi"))
    gi.require_version("Rsvg", "2.0")
    rsvg = cast("_Rsvg", import_module("gi.repository.Rsvg"))

    small = size == SMALL_SIZE
    units = 16 if small else 24
    stroke = 2 if small else 2.25
    path = (
        "M8 3V9 M5 6L8 9 11 6 M3 10V12A1 1 0 0 0 4 13H12A1 1 0 0 0 13 12V10"
        if small
        else "M12 4V13.5 M8 9.5L12 13.5 16 9.5 M4 15V18A2 2 0 0 0 6 20H18A2 2 0 0 0 20 18V15"
    )

    def outline(shape: str, width: float, transform: str = "") -> str:
        return "".join(
            f'<path d="{shape}" {transform} fill="none" stroke="{color}" '
            f'stroke-width="{weight}" stroke-linecap="round" stroke-linejoin="round"/>'
            for color, weight in (("#292D37", width + 0.6), ("#8BB0C0", width))
        )

    x, y, r = (13.2, 2.8, 1.7) if small else (19.7, 4.7, 2.55)
    artwork = outline(path, stroke)
    if frame is not None:
        units = 24
        p = frame / TURN_FRAMES
        angle = 360 * p * p * (3 - 2 * p)
        # The 60° gap starts on the same circle used for the rotation.
        c, r = TURN_CENTER, TURN_RADIUS
        ring = f"M{c + r / 2} {c - r * sqrt(3) / 2:.8f} A{r} {r} 0 1 0 {c + r} {c}"
        artwork = outline(ring, 2.25, f'transform="rotate({angle:.5f} {c} {c})"')
        # Leave the shaft slightly high to balance the heavier arrowhead.
        artwork += outline("M12 8V15.2 M8.8 12L12 15.2 15.2 12", 2.25)
        # The outline must leave a full transparent pixel even at 16 px.
        x, y, r = 19.8, 4.2, 2.25

    dot = ""
    if indicator:
        # On the active icon the notice may cross the ring. Its outline
        # keeps it separate from the moving stroke on both panel themes.
        edge = 'stroke="#292D37" stroke-width="0.8"' if frame is not None else ""
        dot = f'<circle cx="{x}" cy="{y}" r="{r}" fill="{indicator}" {edge}/>'
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {units} {units}">'
        f"{artwork}{dot}</svg>"
    )
    # Area-average the vector at four samples per axis. This suppresses low-ppem
    # curve flattening without adding a blur halo outside a transparent margin.
    side = size * 4
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, side, side)
    viewport = rsvg.Rectangle()
    viewport.x = viewport.y = 0
    viewport.width = viewport.height = side
    if not rsvg.Handle.new_from_data(svg.encode()).render_document(
        cairo.Context(surface),
        viewport,
    ):
        msg = "could not rasterize the tray icon"
        raise RuntimeError(msg)
    blob = io.BytesIO()
    surface.write_to_png(blob)
    blob.seek(0)
    with Image.open(blob) as image:
        return resize(image.convert("RGBA"), (size, size), Image.Resampling.BOX).tobytes()


def main() -> None:
    """Generate or verify the tracked tray atlas."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify the atlas without writing it",
    )
    args = parser.parse_args()
    data = b"".join(
        pixels(size, state, frame)
        for frame in (None, *range(TURN_FRAMES))
        for state in COLORS
        for size in SIZES
    )
    if args.check:
        if not ASSET.is_file() or ASSET.read_bytes() != data:
            parser.error("tray icon atlas is out of date")
    else:
        ASSET.parent.mkdir(parents=True, exist_ok=True)
        ASSET.write_bytes(data)
