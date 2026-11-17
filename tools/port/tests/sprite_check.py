#!/usr/bin/env python3
"""Check the sprites of the title menu in a frame the port dumped against a prediction made without it.

    python3 tools/port/tests/sprite_check.py FRAME.png DISC/title/ts900000.mld [--save] [--cursor N]

The title screen's unit (src/game/menu/title.c) keeps its sprites in tables: for each, a rectangle
on the screen and a rectangle of the one 1024x512 texture all of them share. This script takes those
rectangles (below, as the game sends them: the texture corners are multiples of 1/255), decodes the
texture from the disc with the asset explorer (tools/assets, code that shares nothing with the port),
samples it with its own bilinear filter, and compares every pixel where the sprite is opaque with the
frame. So it checks position, size, orientation, filtering, the shade of a disabled item and the
blending of opaque pixels, for the logo, the two licence lines, the two menu items and the cursor.
It cannot check half-transparent edges (the background behind them is the animated sky) or the sky.

--save: the menu as it is when a memory card holds a save of the game: "Continue" at full brightness
and the cursor beside it, where the menu puts it when that item becomes selectable. --cursor 0 or 1
says which item the cursor is at, when it has been moved since.

Nothing of the disc is copied: the file is read where the user extracted it.
"""

import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))
from tools.assets import explorer, formats, pixels  # noqa: E402

# name, screen x0, y0, x1, y1, texture corners in 255ths (u0, v0, u1, v1), shade in 255ths; in draw order.
# Rectangles: lbl_802F8B7C, lbl_802F8C6C, lbl_802F8F3C (title unit) and the menu's items; corners:
# lbl_802F8A78 entries 0, 3, 12, 4, 9 and 5. "Continue" is drawn at 0.7 when no save can be loaded.
SPRITES = [
    ("logo", 8, 30, 626, 293, (1, 3, 155, 135), 255),
    ("copyright line", 334, 416, 628, 444, (82, 208, 155, 221), 255),
    ("licence line", 419, 396, 630, 424, (92, 227, 145, 241), 255),
    ("New Game", 258, 297, 392, 334, (5, 136, 39, 155), 255),
    ("Continue (disabled)", 255, 337, 391, 372, (5, 156, 39, 174), 178),
    ("cursor", 202, 295, 250, 331, (133, 177, 145, 196), 255),
]
# With a save on the card: the item at full shade (graphics/graphics_helpers.c, fn_801D8F18) and the cursor's second
# rectangle, lbl_802F8D90, 40 lines below its first.
CONTINUE_ENABLED = ("Continue", 255, 337, 391, 372, (5, 156, 39, 174), 255)
CURSOR_AT_CONTINUE = ("cursor at Continue", 202, 335, 250, 371, (133, 177, 145, 196), 255)
TOLERANCE = 3  # in 8-bit steps: two bilinear filters with different rounding, and the shade's rounding


def read_png(path):
    data = Path(path).read_bytes()
    at, width, height, packed = 8, 0, 0, b""
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        if kind == b"IHDR":
            width, height = struct.unpack(">II", data[at + 8:at + 16])
        elif kind == b"IDAT":
            packed += data[at + 8:at + 8 + size]
        at += 12 + size
    raw, row = zlib.decompress(packed), width * 3 + 1
    return width, height, [raw[y * row + 1:(y + 1) * row] for y in range(height)]


def atlas_of(path):
    data, _ = explorer.load(Path(path))
    _, textures, _ = formats.scan_resources(data)
    for texture in textures:
        level = texture["levels"][0]
        if (level["width"], level["height"]) == (1024, 512):
            return pixels.decode(formats.span(data, level["offset"], level["size"]), 1024, 512, texture["format"])
    sys.exit("no 1024x512 texture in " + str(path))


def sample(atlas, u, v):
    """Bilinear sample at texel coordinates (texel centres at .5): (r, g, b, a) and the lowest alpha used."""
    u, v = u - 0.5, v - 0.5
    x, y = int(u // 1), int(v // 1)
    fx, fy = u - x, v - y
    out, lowest = [0.0] * 4, 255
    for dy, wy in ((0, 1 - fy), (1, fy)):
        for dx, wx in ((0, 1 - fx), (1, fx)):
            at = (min(max(y + dy, 0), 511) * 1024 + min(max(x + dx, 0), 1023)) * 4
            for k in range(4):
                out[k] += atlas[at + k] * wx * wy
            lowest = min(lowest, atlas[at + 3])
    return out, lowest


def main():
    arguments = sys.argv[1:]
    sprites = list(SPRITES)
    cursor = 0
    if "--save" in arguments:
        arguments.remove("--save")
        sprites[4] = CONTINUE_ENABLED
        cursor = 1
    if "--cursor" in arguments:
        at = arguments.index("--cursor")
        cursor = int(arguments[at + 1])
        del arguments[at:at + 2]
    if cursor == 1:
        sprites[5] = CURSOR_AT_CONTINUE
    if len(arguments) != 2:
        sys.exit(__doc__)
    width, height, rows = read_png(arguments[0])
    atlas = atlas_of(arguments[1])
    predicted = []  # per sprite: {(x, y): (rgb, opaque)}
    for name, x0, y0, x1, y1, (u0, v0, u1, v1), shade in sprites:
        cells = {}
        for y in range(y0, y1):
            for x in range(x0, x1):
                u = (u0 + (x + 0.5 - x0) / (x1 - x0) * (u1 - u0)) / 255.0 * 1024
                v = (v0 + (y + 0.5 - y0) / (y1 - y0) * (v1 - v0)) / 255.0 * 512
                color, lowest = sample(atlas, u, v)
                if color[3] > 0:
                    cells[(x, y)] = ([c * shade / 255.0 for c in color[:3]], lowest == 255)
        predicted.append(cells)
    failed = False
    for index, (name, *_rest) in enumerate(sprites):
        later = set().union(*[set(cells) for cells in predicted[index + 1:]]) if index + 1 < len(sprites) else set()
        compared = beyond = worst = 0
        total = 0.0
        for (x, y), (color, opaque) in predicted[index].items():
            if not opaque or (x, y) in later or y >= height or x >= width:
                continue
            frame = rows[y][x * 3:x * 3 + 3]
            error = max(abs(frame[k] - color[k]) for k in range(3))
            compared += 1
            total += error
            worst = max(worst, error)
            beyond += error > TOLERANCE
        ok = compared > 0 and beyond == 0
        failed |= not ok
        print("%-20s %6d opaque pixels compared, mean difference %.2f, largest %.1f, %d beyond %d: %s"
              % (name, compared, total / max(1, compared), worst, beyond, TOLERANCE, "ok" if ok else "FAIL"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
