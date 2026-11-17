#!/usr/bin/env python3
"""Compare two frames the port dumped, for instance the same retrace drawn by its two rasterizers.

    python3 tools/port/tests/frame_diff.py A.png B.png [--limit PERCENT]

Prints the mean difference per channel and the share of pixels whose largest channel difference is
more than 3 of 255; fails when that share is above the limit (default 0.5). No libraries needed: the
dumps are uncompressed PNGs.
"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from sprite_check import read_png  # noqa: E402


def main():
    arguments, limit = sys.argv[1:], 0.5
    if "--limit" in arguments:
        at = arguments.index("--limit")
        limit = float(arguments[at + 1])
        del arguments[at:at + 2]
    if len(arguments) != 2:
        sys.exit(__doc__)
    width, height, first = read_png(arguments[0])
    width2, height2, second = read_png(arguments[1])
    if (width, height) != (width2, height2):
        sys.exit("the frames have different sizes: %dx%d and %dx%d" % (width, height, width2, height2))
    total, beyond, worst = [0, 0, 0], 0, 0
    for a, b in zip(first, second):
        for x in range(0, width * 3, 3):
            differences = [abs(a[x + k] - b[x + k]) for k in range(3)]
            for k in range(3):
                total[k] += differences[k]
            largest = max(differences)
            worst = max(worst, largest)
            beyond += largest > 3
    pixels = width * height
    share = 100.0 * beyond / pixels
    ok = share <= limit
    print("%d pixels: mean difference %.2f %.2f %.2f of 255, largest %d, %d (%.3f%%) beyond 3: %s"
          % (pixels, total[0] / pixels, total[1] / pixels, total[2] / pixels, worst, beyond, share, "ok" if ok else "FAIL"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
