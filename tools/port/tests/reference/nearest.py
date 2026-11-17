#!/usr/bin/env python3
"""Find the pair of frames, one of the port and one of a Dolphin capture, that are most alike (Windows, PIL).

    python tools/port/tests/reference/nearest.py CAPTURE FOLDER PORT_FIRST PORT_LAST FIRST LAST
                                                 [--limit MEAN] [--share PERCENT] [--sheet OUT.png]

For scenes whose timing is not the same in the two programs (anything after a battle: its length depends
on the random numbers, which the emulator's run does not share, see docs/port.md). FOLDER holds the
port's dumped frames (SOAL_DUMP); those of retraces PORT_FIRST..PORT_LAST are compared with the capture's
frames FIRST..LAST (build/reference/CAPTURE/Dump/Frames), first at a quarter of the size to find the
pair, then that pair at full size. Frames darker than a mean of 24 are left out: two black frames of a
fade are alike and say nothing. Prints the pair, the mean difference per channel and the share of
pixels more than 8 of 255 apart; fails when the mean is above --limit (default 3) or the share above
--share (default 100: not checked). --sheet writes the port's frame, the capture's and four times their
difference side by side (game content: keep it under build/).
"""
import argparse
import pathlib
import re
import sys

from PIL import Image, ImageChops, ImageStat

ROOT = pathlib.Path(__file__).resolve().parents[4]
DARK = 24


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("capture")
    parser.add_argument("folder")
    parser.add_argument("port_first", type=int)
    parser.add_argument("port_last", type=int)
    parser.add_argument("first", type=int)
    parser.add_argument("last", type=int)
    parser.add_argument("--limit", type=float, default=3.0)
    parser.add_argument("--share", type=float, default=100.0)
    parser.add_argument("--sheet")
    args = parser.parse_args()

    frames = ROOT / "build" / "reference" / args.capture / "Dump" / "Frames"
    small = (160, 120)
    reference = {}
    for n in range(args.first, args.last + 1):
        path = frames / ("framedump_%d.png" % n)
        if path.is_file():
            frame = Image.open(path).convert("RGB").resize(small, Image.BILINEAR)
            if sum(ImageStat.Stat(frame).mean) / 3 >= DARK:
                reference[n] = frame
    ours = {}
    for path in sorted(pathlib.Path(args.folder).glob("frame-*.png")):
        retrace = int(re.search(r"frame-(\d+)\.png$", path.name)[1])
        if args.port_first <= retrace <= args.port_last:
            ours[retrace] = path
    if not reference or not ours:
        sys.exit("FAIL: no frames to compare (%d of the capture, %d of the port)" % (len(reference), len(ours)))

    best = None
    for retrace, path in ours.items():
        picture = Image.open(path).convert("RGB").resize(small, Image.BILINEAR)
        if sum(ImageStat.Stat(picture).mean) / 3 < DARK:
            continue
        for n, frame in reference.items():
            score = sum(ImageStat.Stat(ImageChops.difference(picture, frame)).mean) / 3
            if best is None or score < best[0]:
                best = (score, retrace, n)
    if best is None:
        sys.exit("FAIL: every frame of the port in that range is dark")
    _, retrace, n = best
    port = Image.open(ours[retrace]).convert("RGB")
    capture = Image.open(frames / ("framedump_%d.png" % n)).convert("RGB")
    if capture.size != port.size:
        sys.exit("FAIL: the capture's frames are %dx%d, the port's %dx%d" % (capture.size + port.size))
    difference = ImageChops.difference(port, capture)
    mean = sum(ImageStat.Stat(difference).mean) / 3
    beyond = sum(difference.point(lambda v: 255 if v > 8 else 0).convert("L").point(lambda v: 1 if v else 0)
                 .histogram()[1:])
    share = 100.0 * beyond / (port.width * port.height)
    ok = mean <= args.limit and share <= args.share
    print("port retrace %d, capture frame %d (of %d x %d pairs): mean difference %.2f of 255, %.2f%% of pixels "
          "more than 8 apart: %s" % (retrace, n, len(ours), len(reference), mean, share, "ok" if ok else "FAIL"))
    if args.sheet:
        sheet = Image.new("RGB", (port.width * 3, port.height))
        sheet.paste(port, (0, 0))
        sheet.paste(capture, (port.width, 0))
        sheet.paste(difference.point(lambda v: min(255, v * 4)), (port.width * 2, 0))
        sheet.save(args.sheet)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
