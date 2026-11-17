#!/usr/bin/env python3
"""Summarize the frames the port dumped (SOAL_DUMP): size, share of non-black pixels, mean colour.

    python3 tools/port/tests/frame_stat.py FOLDER [first retrace [last retrace]]

A quick way to see where a run shows something without opening every image. No libraries needed."""
import pathlib
import struct
import sys
import zlib


def read_png(path):
    data = path.read_bytes()
    at, width, height, idat = 8, 0, 0, b""
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + size]
        if kind == b"IHDR":
            width, height = struct.unpack(">II", body[:8])
        elif kind == b"IDAT":
            idat += body
        at += 12 + size
    raw = zlib.decompress(idat)
    row = width * 3 + 1
    return width, height, [raw[y * row + 1:(y + 1) * row] for y in range(height)]


folder = pathlib.Path(sys.argv[1])
first = int(sys.argv[2]) if len(sys.argv) > 2 else 0
last = int(sys.argv[3]) if len(sys.argv) > 3 else 10 ** 9
for path in sorted(folder.glob("frame-*.png")):
    number = int(path.stem.split("-")[1])
    if not first <= number <= last:
        continue
    width, height, rows = read_png(path)
    lit, total = 0, [0, 0, 0]
    for line in rows:
        for x in range(0, width * 3, 3):
            r, g, b = line[x], line[x + 1], line[x + 2]
            if r | g | b:
                lit += 1
            total[0] += r
            total[1] += g
            total[2] += b
    pixels = width * height
    print("%s %dx%d lit %5.1f%% mean %3d %3d %3d" % (path.name, width, height, 100.0 * lit / pixels,
                                                     total[0] // pixels, total[1] // pixels, total[2] // pixels))
