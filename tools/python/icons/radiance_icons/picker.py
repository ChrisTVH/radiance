# Copyright 2026 Christofer Wander Herasme
# SPDX-License-Identifier: Apache-2.0

"""Generate the geometric explorer icon font with Python's standard library."""

import argparse
from collections.abc import Callable, Sequence
from math import acos, atan2, ceil, cos, degrees, hypot, radians, sin
from pathlib import Path
from struct import pack

# Tabler-inspired geometry on a 24-unit grid. Curves stay quadratic all the
# way to the TrueType rasterizer; two-unit strokes have round caps and joins.

STROKE = 2.0
CHECKSUM_MAGIC = 0xB1B0AFBA

Coordinate = tuple[float, float]
Point = tuple[float, float, bool]
Contour = list[Point]
Contours = list[Contour]
Glyph = tuple[Contours, Contours]
FontPoint = tuple[int, int, bool]


def point(x: float, y: float, *, on: bool = True) -> Point:
    """Return a point with its TrueType on-curve flag."""
    return (x, y, on)


def arc(cx: float, cy: float, r: float, start: float, sweep: float) -> Contour:
    """Quadratic segments with tangent controls, spanning at most 45 degrees."""
    count = max(1, ceil(abs(sweep) / 45))
    step = radians(sweep / count)
    angle = radians(start)

    def polar(a: float, radius: float, *, on: bool = True) -> Point:
        return point(cx + radius * cos(a), cy + radius * sin(a), on=on)

    result = [polar(angle, r)]
    for i in range(count):
        a = angle + i * step
        result += [polar(a + step / 2, r / cos(step / 2), on=False), polar(a + step, r)]
    return result


def disc(x: float, y: float, radius: float) -> Contour:
    """Return a closed circular contour."""
    return arc(x, y, radius, 0, 360)[:-1]


def unit(a: Coordinate, b: Coordinate) -> Coordinate:
    """Return the unit vector from a to b."""
    dx, dy = b[0] - a[0], b[1] - a[1]
    length = hypot(dx, dy)
    return dx / length, dy / length


def side(points: Sequence[Coordinate], half: float, *, closed: bool) -> Contour:
    """Offset one side: a tangent arc outside each turn, an intersection inside."""
    result: Contour = []
    for i, (x, y) in enumerate(points):
        prev = unit(points[i - 1], (x, y)) if closed or i else None
        nxt = unit((x, y), points[(i + 1) % len(points)]) if closed or i + 1 < len(points) else None
        if prev is None or nxt is None:
            direction = prev or nxt
            if direction is None:
                msg = "Stroke requires at least two points"
                raise ValueError(msg)
            dx, dy = direction
            result.append(point(x - dy * half, y + dx * half))
            continue
        ax, ay = prev
        bx, by = nxt
        cross, dot = ax * by - ay * bx, ax * bx + ay * by
        if cross * half < 0:
            angle = degrees(atan2(ax * half, -ay * half))
            result.extend(arc(x, y, abs(half), angle, degrees(atan2(cross, dot))))
        else:
            result.append(
                point(
                    x - half * (ay + by) / (1 + dot),
                    y + half * (ax + bx) / (1 + dot),
                ),
            )
    return result


def stroke(*points: Coordinate) -> Contours:
    """Build a rounded, open stroke outline."""
    half = STROKE / 2
    left, right = side(points, half, closed=False), side(points, -half, closed=False)
    ax, ay = unit(points[0], points[1])
    bx, by = unit(points[-2], points[-1])
    end = arc(*points[-1], half, degrees(atan2(bx, -by)), -180)
    start = arc(*points[0], half, degrees(atan2(-ax, ay)), -180)
    return [left + end[1:-1] + list(reversed(right)) + start[1:-1]]


def frame(*points: Coordinate) -> Glyph:
    """Build the outer and inner contours of a closed frame."""
    # Frame vertices are clockwise in screen coordinates.
    return [side(points, -STROKE / 2, closed=True)], [side(points, STROKE / 2, closed=True)]


def rounded_rect(x: float, y: float, w: float, h: float, r: float) -> Contour:
    """Construct a rounded rectangle contour."""
    return (
        arc(x + r, y + r, r, 180, 90)
        + arc(x + w - r, y + r, r, 270, 90)
        + arc(x + w - r, y + h - r, r, 0, 90)
        + arc(x + r, y + h - r, r, 90, 90)
    )


def box(x: float, y: float, w: float, h: float, radius: float = 1) -> Glyph:
    """Construct a stroked box with its hole."""
    half = STROKE / 2
    return (
        [rounded_rect(x - half, y - half, w + STROKE, h + STROKE, radius + half)],
        [
            rounded_rect(
                x + half,
                y + half,
                w - STROKE,
                h - STROKE,
                max(0.25, radius - half),
            ),
        ],
    )


def transform(contours: Contours, matrix: Callable[[float, float], Coordinate]) -> Contours:
    """Transform points without altering their on-curve flags."""
    return [[point(*matrix(x, y), on=on) for x, y, on in line] for line in contours]


def circular_stroke(cx: float, cy: float, r: float, start: float, sweep: float) -> Contours:
    """Build a rounded circular ribbon."""
    # One concentric ribbon instead of a chain of overlapping capsules.
    half = STROKE / 2
    end = start + sweep

    def center(angle: float) -> Coordinate:
        return cx + r * cos(radians(angle)), cy + r * sin(radians(angle))

    return [
        arc(cx, cy, r + half, start, sweep)
        + arc(*center(end), half, end, 180)[1:-1]
        + arc(cx, cy, r - half, end, -sweep)
        + arc(*center(start), half, start + 180, 180)[1:-1],
    ]


BACK = stroke((5, 12), (19, 12)) + stroke((11, 6), (5, 12), (11, 18))
FOLDER, FOLDER_HOLE = frame((4, 5), (9, 5), (12, 8), (20, 8), (20, 19), (4, 19))
PLUS = stroke((9.75, 13.5), (14.25, 13.5)) + stroke((12, 11.25), (12, 15.75))
TICK = stroke((8, 12), (11, 15), (16, 9))
CHEVRON = stroke((7, 9.5), (12, 14.5), (17, 9.5))
CHECKBOX, CHECKBOX_HOLE = box(4, 4, 16, 16, 2)
LIST = [disc(5, y, 1) for y in (6, 12, 18)] + [
    part for y in (6, 12, 18) for part in stroke((10, y), (19, y))
]
GRID_SMALL = [disc(x, y, 1.6) for y in (5, 12, 19) for x in (5, 12, 19)]
GRID_LARGE = [box(x, y, 6, 6) for y in (4, 14) for x in (4, 14)]
FILE, FILE_HOLE = frame((5, 3), (11, 3), (19, 11), (19, 21), (5, 21))
FILE.extend(stroke((11, 3), (11, 11), (19, 11)))
# Extend tangentially to the tip rather than introducing a kink in the arc.
refresh_angle = atan2(-3, 7) - acos(7.5 / hypot(7, 3))
refresh_tangent = (12 + 7.5 * cos(refresh_angle), 12 + 7.5 * sin(refresh_angle))
REFRESH = (
    circular_stroke(12, 12, 7.5, 50, 310 + degrees(refresh_angle))
    + stroke(refresh_tangent, (19, 9))
    + stroke((19, 3.5), (19, 9), (13.5, 9))
)


# Explicit smooth upper/lower lids; preserve the tips and the pupil opening.
def q(x: float, y: float) -> Point:
    """Return an off-curve quadratic control point."""
    return point(x, y, on=False)


EYE = [
    [
        point(2.3, 11.3),
        q(6.7, 5),
        point(12, 5),
        q(17.3, 5),
        point(21.7, 11.3),
        q(22.2, 12),
        point(21.7, 12.7),
        q(17.3, 19),
        point(12, 19),
        q(6.7, 19),
        point(2.3, 12.7),
        q(1.8, 12),
    ],
    disc(12, 12, 3.4),
]
EYE_HOLES = [
    [
        point(4.25, 12),
        q(8, 7),
        point(12, 7),
        q(16, 7),
        point(19.75, 12),
        q(16, 17),
        point(12, 17),
        q(8, 17),
    ],
    disc(12, 12, 1.4),
]
EYELID = (
    [
        [
            point(2.25, 8.65),
            q(7, 14),
            point(12, 14),
            q(17, 14),
            point(21.75, 8.65),
            q(22.4, 7.9),
            point(21.65, 7.25),
            q(20.9, 6.6),
            point(20.25, 7.35),
            q(16.1, 12),
            point(12, 12),
            q(7.9, 12),
            point(3.75, 7.35),
            q(3.1, 6.6),
            point(2.35, 7.25),
            q(1.6, 7.9),
        ],
    ]
    + stroke((6, 11), (4.5, 14))
    + stroke((12, 13), (12, 16))
    + stroke((18, 11), (19.5, 14))
)


# Toolbar, download-state and file-type glyphs share the explorer metrics.
def ellipse(cx: float, cy: float, rx: float, ry: float) -> Contour:
    """Return an ellipse contour."""
    return [(cx + x * rx, cy + y * ry, on) for x, y, on in disc(0, 0, 1)]


def link_add() -> Contours:
    """Construct the direct-link glyph."""
    left = (
        stroke((-2.15, -3), (-4, -3))
        + circular_stroke(-4, 0, 3, 90, 180)
        + stroke((-4, 3), (-2.15, 3))
    )
    links = left + transform(left, lambda x, y: (-x, y)) + stroke((-2.5, 0), (2.5, 0))
    diag = 2**-0.5
    chain = transform(links, lambda x, y: (9.5 + (x + y) * diag, 14 + (y - x) * diag))
    return chain + stroke((16, 4.95), (20.6, 4.95)) + stroke((18.3, 2.65), (18.3, 7.25))


DOWNLOAD = (
    stroke((12, 3.5), (12, 14))
    + stroke((7.8, 9.8), (12, 14), (16.2, 9.8))
    + stroke((4, 14.5), (4, 20), (20, 20), (20, 14.5))
)
PENDING = [c for i in range(6) for c in circular_stroke(12, 12, 8.5, i * 60 - 17, 34)]
FINISHED = ([disc(12, 12, 9.5)] + TICK, [disc(12, 12, 7.5)])
# A smaller fold reserves space for the distinguishing marks below.
PAGE, PAGE_HOLE = frame((4.5, 3), (14.3, 3), (19.5, 8.2), (19.5, 21), (4.5, 21))
PAGE.extend(stroke((14.3, 3), (14.3, 8.2), (19.5, 8.2)))
# The archive page is open at its foot, leaving room for the zipper pull.
# Stagger the teeth down the two sides rather than stacking them in a box.
ARCHIVE_PAGE = (
    stroke((5, 19), (5, 5))
    + circular_stroke(7, 5, 2, 180, 90)
    + stroke((7, 3), (14, 3), (19, 8), (19, 19))
    + circular_stroke(17, 19, 2, 0, 90)
    + stroke((17, 21), (16, 21))
    + circular_stroke(7, 19, 2, 125, 55)
)
PULL, PULL_HOLE = box(9, 17.25, 4, 4.5, 1.8)
ZIPPER = [
    part
    for i in range(6)
    for part in stroke(
        (10 + 2 * (i % 2), 5.25 + 1.9 * i),
        (11 + 2 * (i % 2), 5.25 + 1.9 * i),
    )
] + PULL
DOCUMENT = stroke((8.5, 12.7), (15.5, 12.7)) + stroke((8.5, 16.6), (14, 16.6))
MUSIC = (
    [ellipse(6.35, 17.7, 3.15, 2.35), ellipse(16.75, 15.4, 3.15, 2.35)]
    + stroke((8.65, 17.5), (8.65, 6.2), (19.05, 3.9), (19.05, 15.2))
    + stroke((8.65, 10.4), (19.05, 8.1))
)
WINDOW, WINDOW_HOLE = box(3, 4, 18, 16, 1.6)
PROGRAM = (
    WINDOW
    + stroke((3, 8.6), (21, 8.6))
    + stroke((7.3, 12), (10, 14.5), (7.3, 17))
    + stroke((13.4, 17), (16.8, 17))
)
MOVIE, MOVIE_HOLE = box(2.8, 4, 18.4, 16, 1.5)
# The play triangle is purposefully solid: a second outline would close at 14 px.
PLAY = [
    point(10, 8.9),
    q(10, 8.2),
    point(10.6, 8.55),
    point(15.2, 11.55),
    q(15.9, 12),
    point(15.2, 12.45),
    point(10.6, 15.45),
    q(10, 15.8),
    point(10, 15.1),
]
VIDEO = (
    MOVIE
    + [PLAY]
    + stroke((7, 4), (7, 20))
    + stroke((17.4, 4), (17.4, 20))
    + stroke((2.8, 12), (7, 12))
    + stroke((17.4, 12), (21.2, 12))
)
QUESTION = (
    circular_stroke(10.7, 12, 2.35, 195, 230)
    + stroke((11.69, 14.13), (10.7, 14.6), (10.7, 15.25))
    + [disc(10.7, 18.4, 1)]
)
# Browser chrome: a single tab and an open viewport.
BROWSER, BROWSER_HOLE = box(4, 4, 16, 16, 2)
BROWSER.extend(stroke((4, 8), (20, 8)) + stroke((8, 4), (8, 8)))
# Tabler search: radius-seven ring centered at (10, 10), diagonal handle.
SEARCH = [disc(10, 10, 8)] + stroke((21, 21), (15, 15))
SEARCH_HOLE = [disc(10, 10, 6)]

# Native browser chrome uses these same 24-unit paths. Append new glyphs
# instead of changing the established font mappings for existing controls.
BROWSER_PLUS = stroke((12, 8), (12, 16)) + stroke((8, 12), (16, 12))
EXPAND = stroke((14, 5), (19, 5), (19, 10)) + stroke((10, 19), (5, 19), (5, 14))
RESTORE = stroke((14, 5), (14, 10), (19, 10)) + stroke((10, 19), (10, 14), (5, 14))
SIDEBAR, SIDEBAR_HOLE = box(4, 4, 16, 16, 2)
SIDEBAR.extend(stroke((9, 4), (9, 20)) + stroke((14, 10), (16, 12), (14, 14)))
GLOBE = [disc(12, 12, 10)] + stroke((3, 12), (21, 12))
GLOBE_HOLE = [disc(12, 12, 8)]
# Elliptical meridians meet the outline at the poles.
for side_sign in [-1, 1]:
    GLOBE.extend(
        stroke(
            *[
                (12 + side_sign * 4.5 * sin(radians(a)), 12 - 9 * cos(radians(a)))
                for a in range(0, 181, 15)
            ]
        )
    )
LAYERS, LAYERS_HOLE = frame((3, 8), (12, 3), (21, 8), (12, 13))
LAYERS.extend(stroke((3, 12), (12, 17), (21, 12)) + stroke((3, 16), (12, 21), (21, 16)))
SHIELD, SHIELD_HOLE = frame(
    (12, 3),
    (20, 6),
    (20, 11),
    (19.35, 14.65),
    (17.75, 17.15),
    (15.25, 19.35),
    (12, 21),
    (8.75, 19.35),
    (6.25, 17.15),
    (4.65, 14.65),
    (4, 11),
    (4, 6),
)
SHIELD.extend(stroke((9, 12), (11, 14), (15, 10)))


# Tabler pointer-down (user-provided SVG). Sample the two short circular
# corners of the pointer path; the shared stroke routine supplies round joins.
def pointer_arc(a: Coordinate, b: Coordinate, r: float) -> list[Coordinate]:
    """Sample the short circular corners of the pointer glyph."""
    x, y = ((a[0] - b[0]) / 2, (a[1] - b[1]) / 2)
    k = -((r * r / (x * x + y * y) - 1) ** 0.5)
    cx = (a[0] + b[0]) / 2 + k * y
    cy = (a[1] + b[1]) / 2 - k * x
    begin = atan2(a[1] - cy, a[0] - cx)
    end = atan2(b[1] - cy, b[0] - cx)
    sweep = -((begin - end) % (2 * radians(180)))
    return [
        (cx + r * cos(begin + sweep * j / 8), cy + r * sin(begin + sweep * j / 8))
        for j in range(1, 8)
    ]


POINTER_DOWN = (
    stroke(
        (15.992, 13.436),
        (14.778, 12.222),
        (17.891, 10.132),
        *pointer_arc((17.891, 10.132), (17.582, 7.904), 1.2),
        (17.582, 7.904),
        (4, 4),
        (7.904, 17.563),
        *pointer_arc((7.904, 17.563), (10.132, 17.871), 1.2),
        (10.132, 17.871),
        (12.222, 14.778),
        (13.393, 15.949),
    )
    + stroke((19, 16), (19, 22))
    + stroke((22, 19), (19, 22), (16, 19))
)


# E600-E610. Keep order and metrics compatible with the existing UI.
GLYPHS: list[Glyph] = [
    (BACK, []),
    (transform(BACK, lambda x, y: (24 - x, y)), []),
    (transform(BACK, lambda x, y: (24 - y, x)), []),
    (FOLDER + PLUS, FOLDER_HOLE),
    (LIST, []),
    (GRID_SMALL, []),
    (
        [part for solid, _ in GRID_LARGE for part in solid],
        [part for _, holes in GRID_LARGE for part in holes],
    ),
    (FOLDER, FOLDER_HOLE),
    (FILE, FILE_HOLE),
    (REFRESH, []),
    (CHEVRON, []),
    (CHECKBOX, CHECKBOX_HOLE),
    (CHECKBOX + TICK, CHECKBOX_HOLE),
    (EYE, EYE_HOLES),
    (EYELID, []),
    (CHEVRON, []),
    (transform(CHEVRON, lambda x, y: (x, 24 - y)), []),
    # E611-E61C: direct links, states, file categories and integrated browser.
    (link_add(), []),
    (DOWNLOAD, []),
    (PENDING, []),
    FINISHED,
    (
        [part for solid, _ in GRID_LARGE for part in solid],
        [part for _, holes in GRID_LARGE for part in holes],
    ),
    (ARCHIVE_PAGE + ZIPPER, PULL_HOLE),
    (PAGE + DOCUMENT, PAGE_HOLE),
    (MUSIC, []),
    (PROGRAM, WINDOW_HOLE),
    (VIDEO, MOVIE_HOLE),
    (PAGE + QUESTION, PAGE_HOLE),
    (BROWSER, BROWSER_HOLE),
    (SEARCH, SEARCH_HOLE),
    (BROWSER_PLUS, []),
    (EXPAND, []),
    (RESTORE, []),
    (SIDEBAR, SIDEBAR_HOLE),
    (GLOBE, GLOBE_HOLE),
    (LAYERS, LAYERS_HOLE),
    (SHIELD, SHIELD_HOLE),
    (POINTER_DOWN, []),
]


def checksum(blob: bytes) -> int:
    """Calculate the 32-bit TrueType table checksum."""
    blob += bytes(-len(blob) % 4)
    return sum(int.from_bytes(blob[i : i + 4], "big") for i in range(0, len(blob), 4)) & 0xFFFFFFFF


def contour(points: Contour, *, hole: bool = False) -> list[FontPoint]:
    """Orient and scale the contour for the font rasterizer."""
    area = sum(
        a * d - b * c for (a, b, _), (c, d, _) in zip(points, points[1:] + points[:1], strict=True)
    )
    if (area < 0) != hole:
        points = points[::-1]
    return [(round(40 * x + 20), round(830 - 40 * y), on) for x, y, on in points]


def outline(solid: Contours, holes: Contours) -> tuple[bytes, int]:
    """Encode a glyph outline and its left-side bearing."""
    contours = [contour(p) for p in solid] + [contour(p, hole=True) for p in holes]
    points = [p for line in contours for p in line]
    xs = [x for x, _, _ in points]
    ys = [y for _, y, _ in points]
    flags = [int(on) for _, _, on in points]
    ends = [sum(map(len, contours[:i])) - 1 for i in range(1, len(contours) + 1)]
    data = pack(">5h", len(contours), min(xs), min(ys), max(xs), max(ys))
    data += pack(f">{len(ends)}HH", *ends, 0)
    flags[0] |= 0x40  # OVERLAP_SIMPLE: branches may overlap the parent stroke.
    data += bytes(flags)
    for coordinates in (xs, ys):
        prev = 0
        for coord in coordinates:
            data += pack(">h", coord - prev)
            prev = coord
    return data + bytes(-len(data) % 4), min(xs)


def font() -> bytes:
    """Assemble the TrueType font without changing the established metrics."""
    glyphs = [(b"", 0)] + [outline(*glyph) for glyph in GLYPHS]
    offsets, outlines = [0], b""
    for data, _ in glyphs:
        outlines += data
        offsets.append(len(outlines))
    n = len(GLYPHS)
    first, last = 0xE600, 0xE600 + n - 1
    # A BMP format-4 cmap with one contiguous private-use segment.
    cmap = pack(
        ">14H",
        4,
        32,
        0,
        4,
        4,
        1,
        0,
        last,
        0xFFFF,
        0,
        first,
        0xFFFF,
        (1 - first) % 65536,
        1,
    ) + bytes(4)
    names = [
        (1, "Radiance Explorer Icons"),
        (2, "Regular"),
        (3, "RadianceExplorerIcons-Regular"),
        (4, "Radiance Explorer Icons"),
        (6, "RadianceExplorerIcons-Regular"),
    ]
    records, strings = b"", b""
    for name_id, value in names:
        encoded = value.encode("utf-16-be")
        records += pack(">6H", 3, 1, 0x409, name_id, len(encoded), len(strings))
        strings += encoded
    tables = {
        b"cmap": pack(">HHHHI", 0, 1, 3, 1, 12) + cmap,
        b"glyf": outlines,
        b"head": pack(
            ">4IHHqq4h3H",
            0x10000,
            0x10000,
            0,
            0x5F0F3CF5,
            3,
            1000,
            0,
            0,
            0,
            -150,
            1000,
            850,
            0,
            8,
            2,
        )
        + pack(">hh", 1, 0),
        b"hhea": pack(
            ">I3hH11hH",
            0x10000,
            850,
            -150,
            0,
            1000,
            0,
            0,
            1000,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            len(glyphs),
        ),
        b"hmtx": b"".join(pack(">Hh", 1000, lsb) for _, lsb in glyphs),
        b"loca": pack(f">{len(offsets)}I", *offsets),
        b"maxp": pack(
            ">I14H",
            0x10000,
            len(glyphs),
            max(sum(map(len, solid + holes)) for solid, holes in GLYPHS),
            max(len(solid) + len(holes) for solid, holes in GLYPHS),
            0,
            0,
            2,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ),
        b"name": pack(">HHH", 0, len(names), 6 + len(records)) + records + strings,
        b"post": pack(">IIhhIIIII", 0x30000, 0, 0, 0, 1, 0, 0, 0, 0),
    }
    table_count = len(tables)
    directory, data = b"", b""
    head_offset = 0
    for tag, table in sorted(tables.items()):
        offset = 12 + 16 * table_count + len(data)
        directory += pack(">4sIII", tag, checksum(table), offset, len(table))
        data += table + bytes(-len(table) % 4)
        if tag == b"head":
            head_offset = offset
    power = table_count.bit_length() - 1
    header = pack(
        ">IHHHH",
        0x10000,
        table_count,
        16 << power,
        power,
        16 * (table_count - (1 << power)),
    )
    output = bytearray(header + directory + data)
    output[head_offset + 8 : head_offset + 12] = pack(
        ">I",
        (CHECKSUM_MAGIC - checksum(bytes(output))) & 0xFFFFFFFF,
    )
    if checksum(bytes(output)) != CHECKSUM_MAGIC:
        msg = "Invalid TrueType checksum"
        raise ValueError(msg)
    return bytes(output)


def main() -> None:
    """Generate or verify the tracked picker font."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify the font without writing it",
    )
    args = parser.parse_args()
    assets = Path(__file__).resolve().parents[4] / "crates" / "desktop" / "assets"
    path = assets / "file-picker" / "picker-icons.ttf"
    data = font()
    if args.check:
        if not path.is_file() or path.read_bytes() != data:
            parser.error("picker icon font is out of date")
    else:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
