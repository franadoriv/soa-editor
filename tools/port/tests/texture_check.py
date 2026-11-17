#!/usr/bin/env python3
"""Compare the textures the port decoded for a frame with the asset explorer's decoding of the disc.

    python3 tools/port/tests/texture_check.py DUMP_FOLDER DISC_FILE [DISC_FILE ...]

The port writes the textures a dumped frame used when run with SOAL_TRACE=textures (raw R, G, B, A
bytes; port/host/gfx_tex.c decoded them from game memory). The asset explorer (tools/assets) decodes
the same textures from the disc's files with code of its own: its container parsing, its AKLZ
decompression and its pixel decoders. A dumped texture passes when a texture of the given disc files
has the same size and exactly the same pixels. Textures the game makes at run time (font glyphs, frame
buffer copies) are in no file and are listed as such.

Nothing of the disc is copied: the files are read where the user extracted them.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))
from tools.assets import explorer, formats, pixels  # noqa: E402

NAME = re.compile(r"texture-(\d+)-([0-9A-F]{8})-(\d+)x(\d+)-f([0-9A-F])\.rgba$")


def disc_textures(path):
    """{(width, height): [RGBA bytes]} of the first level of every texture in a disc file."""
    data, _ = explorer.load(Path(path))
    _, textures, _ = formats.scan_resources(data)
    found = {}
    for texture in textures:
        level = texture["levels"][0]
        try:
            palette = formats.tpl_palette(data, texture["palette"]) if texture["palette"] else None
            rgba = pixels.decode(formats.span(data, level["offset"], level["size"]), level["width"],
                                 level["height"], texture["format"], palette)
        except ValueError:
            continue  # needs a palette that is not in the file
        found.setdefault((level["width"], level["height"]), []).append(rgba)
    return found


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    reference = {}
    for path in sys.argv[2:]:
        for size, images in disc_textures(path).items():
            reference.setdefault(size, []).extend(images)
    print("%d textures decoded from %d disc file(s) by the asset explorer"
          % (sum(len(v) for v in reference.values()), len(sys.argv) - 2))
    equal, other = 0, []
    for path in sorted(Path(sys.argv[1]).glob("texture-*.rgba")):
        match = NAME.search(path.name)
        if not match:
            continue
        size = (int(match[3]), int(match[4]))
        dumped = path.read_bytes()
        if any(dumped == image for image in reference.get(size, [])):
            equal += 1
        else:
            candidates = reference.get(size, [])
            closest = min((sum(a != b for a, b in zip(dumped, image)) for image in candidates), default=None)
            other.append("%s: %s" % (path.name, "in no given file" if closest is None
                                     else "%d of %d bytes differ from the closest" % (closest, len(dumped))))
    print("%d textures of the frame equal the explorer's decoding, pixel for pixel" % equal)
    for line in other:
        print("not matched: " + line)
    return 0 if equal and not other else 1


if __name__ == "__main__":
    sys.exit(main())
