#!/usr/bin/env python3
"""Generate the geometric explorer icon font with Python's standard library."""

import argparse
from pathlib import Path
from struct import pack


def rect(x, y, w, h):
    return [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]


BACK = [(3, 12), (9, 6), (11, 8), (8, 11), (21, 11), (21, 13),
        (8, 13), (11, 16), (9, 18)]
FOLDER = [(2, 5), (9, 5), (12, 8), (22, 8), (22, 21), (2, 21)]
PLUS = [(10, 13), (12, 13), (12, 10), (14, 10), (14, 13), (17, 13),
        (17, 15), (14, 15), (14, 18), (12, 18), (12, 15), (10, 15)]
TICK = [(6, 12), (8, 10), (11, 13), (17, 7), (19, 9), (11, 17)]

# The eye is a geometric ring with a separate pupil; the closed state
# is a single curved eyelid and short lashes (not an eye with a slash).
EYE = [(1, 12), (4, 9), (7, 7), (10, 6), (14, 6), (17, 7), (20, 9),
       (23, 12), (20, 15), (17, 17), (14, 18), (10, 18), (7, 17), (4, 15)]
EYE_INNER = [(4, 12), (6, 10), (9, 9), (11, 8), (13, 8), (15, 9),
             (18, 10), (20, 12), (18, 14), (15, 15), (13, 16), (11, 16),
             (9, 15), (6, 14)]
PUPIL = [(9, 12), (10, 10), (12, 9), (14, 10), (15, 12),
         (14, 14), (12, 15), (10, 14)]
EYELID = [(2, 9), (5, 11), (8, 12), (11, 13), (13, 13), (16, 12),
          (19, 11), (22, 9), (23, 11), (20, 13), (20, 16), (18, 16),
          (18, 14), (15, 15), (13, 15), (13, 18), (11, 18), (11, 15),
          (9, 15), (6, 14), (6, 16), (4, 16), (4, 13), (1, 11)]

# Reflect one outline about the em center so disclosure states have the same
# bounds, advance, and baseline at every display scale.
DISCLOSURE = [(4, 8), (6, 6), (12, 14), (18, 6), (20, 8), (12, 18)]

# E600–E610. Each entry has solid contours and, optionally, cutouts.
GLYPHS = [
    ([BACK], []),
    ([[(24 - x, y) for x, y in BACK]], []),
    ([[(24 - y, x) for x, y in BACK]], []),
    ([FOLDER], [PLUS]),
    ([part for y in (5, 11, 17) for part in (rect(3, y, 3, 2), rect(8, y, 13, 2))], []),
    ([rect(x, y, 4, 4) for y in (3, 10, 17) for x in (3, 10, 17)], []),
    ([rect(x, y, 7, 7) for y in (4, 13) for x in (4, 13)], []),
    ([FOLDER], []),
    ([[(5, 2), (14, 2), (20, 8), (20, 22), (5, 22)]], []),
    ([[(20, 3), (20, 9), (14, 9), (16, 7), (14, 6), (11, 6), (8, 8),
       (7, 11), (7, 14), (9, 17), (12, 18), (15, 17), (17, 15),
       (20, 15), (18, 19), (15, 21), (11, 21), (7, 19), (4, 15),
       (4, 10), (6, 6), (9, 4), (13, 3), (17, 5)]], []),
    ([[(5, 9), (19, 9), (12, 16)]], []),
    ([rect(3, 3, 18, 18)], [rect(5, 5, 14, 14)]),
    ([rect(3, 3, 18, 18)], [TICK]),
    ([EYE, PUPIL], [EYE_INNER]),
    ([EYELID], []),
    ([DISCLOSURE], []),
    ([[(x, 24 - y) for x, y in DISCLOSURE]], []),
]


def checksum(blob):
    blob += bytes(-len(blob) % 4)
    return sum(int.from_bytes(blob[i:i + 4], 'big') for i in range(0, len(blob), 4)) & 0xffffffff


def contour(points, hole=False):
    area = sum(a * d - b * c for (a, b), (c, d) in zip(points, points[1:] + points[:1]))
    if (area < 0) != hole:
        points = points[::-1]
    return [(40 * x + 20, 830 - 40 * y) for x, y in points]


def outline(solid, holes):
    contours = [contour(p) for p in solid] + [contour(p, True) for p in holes]
    points = [p for line in contours for p in line]
    xs, ys = map(list, zip(*points))
    ends = [sum(map(len, contours[:i])) - 1 for i in range(1, len(contours) + 1)]
    data = pack('>5h', len(contours), min(xs), min(ys), max(xs), max(ys))
    data += pack(f'>{len(ends)}HH', *ends, 0)
    data += bytes([1]) * len(points)  # All contour points are on-curve.
    for coordinates in (xs, ys):
        prev = 0
        for coord in coordinates:
            data += pack('>h', coord - prev)
            prev = coord
    return data + bytes(-len(data) % 4), min(xs)


def font():
    glyphs = [(b'', 0)] + [outline(*glyph) for glyph in GLYPHS]
    offsets, outlines = [0], b''
    for data, _ in glyphs:
        outlines += data
        offsets.append(len(outlines))
    n = len(GLYPHS)
    first, last = 0xe600, 0xe600 + n - 1
    # A BMP format-4 cmap with one contiguous private-use segment.
    cmap = pack('>14H', 4, 32, 0, 4, 4, 1, 0, last, 0xffff, 0, first,
                0xffff, (1 - first) % 65536, 1) + bytes(4)
    names = [(1, 'Radiance Explorer Icons'), (2, 'Regular'), (3, 'RadianceExplorerIcons-Regular'),
             (4, 'Radiance Explorer Icons'), (6, 'RadianceExplorerIcons-Regular')]
    records, strings = b'', b''
    for name_id, value in names:
        value = value.encode('utf-16-be')
        records += pack('>6H', 3, 1, 0x409, name_id, len(value), len(strings))
        strings += value
    tables = {
        b'cmap': pack('>HHHHI', 0, 1, 3, 1, 12) + cmap,
        b'glyf': outlines,
        b'head': pack('>4IHHqq4h3H', 0x10000, 0x10000, 0, 0x5f0f3cf5,
                      3, 1000, 0, 0, 0, -150, 1000, 850, 0, 8, 2) + pack('>hh', 1, 0),
        b'hhea': pack('>I3hH11hH', 0x10000, 850, -150, 0, 1000, 0, 0, 1000,
                      1, 0, 0, 0, 0, 0, 0, 0, len(glyphs)),
        b'hmtx': b''.join(pack('>Hh', 1000, lsb) for _, lsb in glyphs),
        b'loca': pack(f'>{len(offsets)}I', *offsets),
        b'maxp': pack('>I14H', 0x10000, len(glyphs), 100, 10, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0),
        b'name': pack('>HHH', 0, len(names), 6 + len(records)) + records + strings,
        b'post': pack('>IIhhIIIII', 0x30000, 0, 0, 0, 1, 0, 0, 0, 0),
    }
    table_count = len(tables)
    directory, data = b'', b''
    head_offset = 0
    for tag, table in sorted(tables.items()):
        offset = 12 + 16 * table_count + len(data)
        directory += pack('>4sIII', tag, checksum(table), offset, len(table))
        data += table + bytes(-len(table) % 4)
        if tag == b'head':
            head_offset = offset
    power = table_count.bit_length() - 1
    header = pack('>IHHHH', 0x10000, table_count, 16 << power, power,
                  16 * (table_count - (1 << power)))
    output = bytearray(header + directory + data)
    output[head_offset + 8:head_offset + 12] = pack('>I', (0xb1b0afba - checksum(output)) & 0xffffffff)
    assert checksum(bytes(output)) == 0xb1b0afba
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='verify the font without writing it')
    args = parser.parse_args()
    assets = Path(__file__).resolve().parents[2] / 'crates' / 'desktop' / 'assets'
    path = assets / 'file-picker' / 'picker-icons.ttf'
    data = font()
    if args.check:
        if not path.is_file() or path.read_bytes() != data:
            parser.error('picker icon font is out of date')
    else:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


if __name__ == '__main__':
    main()
