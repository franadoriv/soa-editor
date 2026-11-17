#!/usr/bin/env python3
"""Compare a stretch of an emulator capture (reference/capture.py) with the port's recorded run.

    python tools/port/tests/reference/frames.py CAPTURE VIDEO FIRST LAST OFFSET [--step N] [--reach R]
                                                [--xfb] [--sheet OUT.png] [--mean M] [--share P]

CAPTURE is the capture's name (build/reference/NAME) or a folder of framedump_N.png files; VIDEO is the
port's SOAL_VIDEO file: the screen at every second retrace, raw 640x480 RGB, which is one picture per
frame of the game, as the emulator dumps one per frame it presents. Reference frame N (FIRST..LAST,
every --step) is set beside the port's frame N+OFFSET; --reach R also tries R frames before and after
and keeps the closest (default 1), since loading takes a different number of frames in the two.

Printed: which offsets were the closest, the mean difference per channel (of 255), the share of pixels
whose largest channel difference is more than 8, the largest difference of any pixel, and the frames
that differ most. With --mean or --share the exit status says whether the average mean difference and
the worst frame's share stay below those limits. --sheet writes six frames of the stretch side by side
(reference, port, difference times four) to look at.

--xfb: for captures of Dolphin's software renderer. It keeps the external frame buffer as the hardware
does, Y'CbCr 4:2:2 with one colour pair for every two pixels, and its dumps are that buffer turned back
to RGB; the port dumps the embedded frame buffer's RGB. So the port's frame is put through the same
encoding and back before it is measured (the search for the closest frame uses the plain frames).

Needs PIL (pip install pillow). A 640x528 reference (capture.py --corrected) is resized to 640x480.
"""
import collections
import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageStat

ROOT = Path(__file__).resolve().parents[4]
WIDTH, HEIGHT = 640, 480
SIZE = WIDTH * HEIGHT * 3


def measure(a, b):
    """Mean difference per channel, share of pixels more than 8 apart, largest difference, the difference."""
    d = ImageChops.difference(a, b)
    r, g, bl = d.split()
    hist = ImageChops.lighter(ImageChops.lighter(r, g), bl).histogram()
    largest = max(i for i, count in enumerate(hist) if count)
    return sum(ImageStat.Stat(d).mean) / 3, 100.0 * sum(hist[9:]) / (WIDTH * HEIGHT), largest, d


def xfb_round_trip(image):
    """RGB to the external frame buffer's Y'CbCr 4:2:2 and back, as Dolphin's software renderer does
    between the picture it draws and the picture it dumps: BT.601, both chroma samples of a pixel pair
    filtered 1-2-1 around the pair's first pixel with the borders repeated, one chroma pair for both
    pixels on the way back. The rounding is the variant that reproduces its dumps best, of 48 tried
    on four frames (a flat grey, a logo, the title menu by day and at sunset): the usual integer
    coefficients with rounding on the way in, the usual decimal ones cut off on the way back. A flat
    grey then comes back exact, the logo to 0.03 of 255 on average, the menu to 0.4."""
    width, height = image.size
    data = image.tobytes()
    out = bytearray(len(data))
    for y in range(height):
        row = data[y * width * 3:(y + 1) * width * 3]
        luma, cb, cr = [0] * (width + 2), [0] * (width + 2), [0] * (width + 2)
        for x in range(width):
            r, g, b = row[3 * x], row[3 * x + 1], row[3 * x + 2]
            luma[x + 1] = (66 * r + 129 * g + 25 * b + 128) >> 8
            cb[x + 1] = (-38 * r - 74 * g + 112 * b + 128) >> 8
            cr[x + 1] = (112 * r - 94 * g - 18 * b + 128) >> 8
        cb[0], cr[0], cb[width + 1], cr[width + 1] = cb[1], cr[1], cb[width], cr[width]
        base = y * width * 3
        for x in range(0, width, 2):
            i = x + 1
            u = (cb[i - 1] + 2 * cb[i] + cb[i + 1]) >> 2
            v = (cr[i - 1] + 2 * cr[i] + cr[i + 1]) >> 2
            for n in (0, 1):
                level = 1.164 * luma[i + n]
                at = base + 3 * (x + n)
                out[at] = max(0, min(255, int(level + 1.596 * v)))
                out[at + 1] = max(0, min(255, int(level - 0.392 * u - 0.813 * v)))
                out[at + 2] = max(0, min(255, int(level + 2.017 * u)))
    return Image.frombytes("RGB", image.size, bytes(out))


def take(arguments, name, convert, fallback):
    if name not in arguments:
        return fallback
    at = arguments.index(name)
    value = convert(arguments[at + 1])
    del arguments[at:at + 2]
    return value


def main():
    arguments = sys.argv[1:]
    xfb = "--xfb" in arguments
    if xfb:
        arguments.remove("--xfb")
    step, reach = take(arguments, "--step", int, 1), take(arguments, "--reach", int, 1)
    sheet = take(arguments, "--sheet", str, None)
    mean_limit, share_limit = take(arguments, "--mean", float, None), take(arguments, "--share", float, None)
    if len(arguments) != 5:
        sys.exit(__doc__)
    folder = Path(arguments[0])
    if not folder.is_dir():
        folder = ROOT / "build" / "reference" / arguments[0] / "Dump" / "Frames"
    video = open(arguments[1], "rb")
    first, last, offset = (int(v) for v in arguments[2:5])

    def port(k):
        if k < 0:
            return None
        video.seek(k * SIZE)
        data = video.read(SIZE)
        return Image.frombytes("RGB", (WIDTH, HEIGHT), data) if len(data) == SIZE else None

    rows, offsets, kept = [], collections.Counter(), {}
    wanted = set(range(first, last + 1, max(step, (last - first) // 5 // step * step or step))) if sheet else set()
    for n in range(first, last + 1, step):
        path = folder / ("framedump_%d.png" % n)
        if not path.is_file():
            break
        reference = Image.open(path).convert("RGB")
        if reference.size != (WIDTH, HEIGHT):
            reference = reference.resize((WIDTH, HEIGHT), Image.BILINEAR)
        best = None
        for k in range(n + offset - reach, n + offset + reach + 1):
            frame = port(k)
            if frame is None:
                continue
            result = measure(reference, frame)
            if best is None or result[0] < best[0][0]:
                best = (result, k, frame)
        if best is None:
            break
        result, k, frame = best
        if xfb:
            frame = xfb_round_trip(frame)
            result = measure(reference, frame)
        mean, share, largest, difference = result
        offsets[k - n] += 1
        rows.append((share, mean, largest, n, k))
        if n in wanted and len(kept) < 6:
            kept[n] = (k, reference, frame, difference)
    if not rows:
        sys.exit("no frames to compare")
    count = len(rows)
    average, worst_share = sum(r[1] for r in rows) / count, max(r[0] for r in rows)
    print("%d reference frames, %d..%d every %d, against the port's at %+d (within %d)%s"
          % (count, first, rows[-1][3], step, offset, reach, ", through the video encoding" if xfb else ""))
    print("  closest at: " + ", ".join("%+d: %d" % item for item in sorted(offsets.items())))
    print("  mean difference per channel: %.2f of 255 on average, %.2f in the worst frame"
          % (average, max(r[1] for r in rows)))
    print("  pixels more than 8 apart: %.2f%% on average, %.2f%% in the worst frame"
          % (sum(r[0] for r in rows) / count, worst_share))
    print("  largest difference of a pixel: %d" % max(r[2] for r in rows))
    for share, mean, largest, n, k in sorted(rows, reverse=True)[:3]:
        print("  reference %5d, port %5d: mean %.2f, %.2f%% beyond 8, largest %d" % (n, k, mean, share, largest))
    if sheet and kept:
        out = Image.new("RGB", (3 * 427, len(kept) * 320))
        for i, (n, (k, reference, frame, difference)) in enumerate(sorted(kept.items())):
            panels = ((reference, "reference %d" % n), (frame, "port %d" % k),
                      (difference.point(lambda v: min(255, v * 4)), "difference x4"))
            for j, (image, label) in enumerate(panels):
                small = image.resize((427, 320), Image.BILINEAR)
                ImageDraw.Draw(small).text((4, 4), label, fill=(255, 0, 0))
                out.paste(small, (j * 427, i * 320))
        out.save(sheet)
    ok = (mean_limit is None or average <= mean_limit) and (share_limit is None or worst_share <= share_limit)
    if mean_limit is not None or share_limit is not None:
        print("  " + ("ok" if ok else "FAIL: beyond the limits"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
