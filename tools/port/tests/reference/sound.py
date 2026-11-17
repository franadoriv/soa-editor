#!/usr/bin/env python3
"""Compare the port's sound output (SOAL_WAV) with an emulator capture's (reference/capture.py).

    python tools/port/tests/reference/sound.py CAPTURE PORT.wav [--probe S] [--around S] [--from S] [--to S]
                                               [--step S] [--limit C]

CAPTURE is the capture's name (build/reference/NAME) or its *dspdump.wav. Both files are the samples
the game's sound processor program put out, left then right, 32,000 a second by the console's nominal
clock; Dolphin's file has an unfinished header when the emulator was stopped from outside, so it is
read as raw samples after the 44 header bytes.

Half a second of the reference at --probe (default 26 s, in the title music with capture.py's input)
is searched in the port's file, within three seconds of the same moment plus --around (the port's
music starts earlier when its START comes earlier). Then, for a half-second window every --step seconds of the reference
from --from to --to, the best alignment within 400 samples is found and printed: the correlation (1.0
is the same signal), the gain, and the drift in samples. Music is a continuous stream, so its drift
stays 0; sounds started by a button press sit where the press fell, which differs between the two
(they load at different speeds), so a window with such a sound correlates less. With --limit the exit
status says whether the median correlation is above it. No libraries needed; pure Python, so slow.
"""
import argparse
import array
import sys
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from music_check import best_lag  # noqa: E402

ROOT = Path(__file__).resolve().parents[4]
RATE = 32000


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("capture")
    parser.add_argument("port")
    parser.add_argument("--probe", type=float, default=26.0)
    parser.add_argument("--around", type=float, default=0.0)
    parser.add_argument("--from", dest="first", type=float, default=22.0)
    parser.add_argument("--to", dest="last", type=float, default=76.0)
    parser.add_argument("--step", type=float, default=6.0)
    parser.add_argument("--limit", type=float)
    args = parser.parse_args()

    path = Path(args.capture)
    if not path.is_file():
        found = sorted((ROOT / "build" / "reference" / args.capture / "Dump" / "Audio").glob("*dspdump.wav"))
        if not found:
            sys.exit("no *dspdump.wav in the capture %s" % args.capture)
        path = found[-1]
    raw = path.read_bytes()[44:]
    mixed = array.array("h")
    mixed.frombytes(raw[:len(raw) // 4 * 4])
    reference = [mixed[0::2], mixed[1::2]]
    with wave.open(args.port, "rb") as handle:
        mixed = array.array("h")
        mixed.frombytes(handle.readframes(handle.getnframes()))
    port = [mixed[0::2], mixed[1::2]]
    if sys.byteorder == "big":
        for channel in reference + port:
            channel.byteswap()
    print("reference: %.2f s; port: %.2f s" % (len(reference[0]) / RATE, len(port[0]) / RATE))

    window = RATE // 2
    at = int(args.probe * RATE)
    probe = reference[0][at:at + window]
    score, lag, _ = best_lag(port[0][::8], probe[::8], 0, (at + int(args.around * RATE)) // 8, 3 * RATE // 8)
    score, lag, gain = best_lag(port[0], probe, 0, lag * 8, 16)
    offset = lag - at
    print("second %.1f of the reference is %+.3f s away in the port's file (correlation %.4f, gain %.3f)"
          % (args.probe, offset / RATE, score, gain))

    scores, second = [], args.first
    while second <= args.last:
        at = int(second * RATE)
        row = "%5.1f s:" % second
        for channel, name in enumerate(("left", "right")):
            probe = reference[channel][at:at + window]
            if len(probe) < window or at + offset + window + 400 > len(port[channel]):
                break
            score, lag, gain = best_lag(port[channel], probe, 0, at + offset, 400)
            scores.append(score)
            row += "  %s correlation %.4f, gain %.3f, drift %+d" % (name, score, gain, lag - at - offset)
        print(row, flush=True)
        second += args.step
    if not scores:
        sys.exit("nothing to compare")
    scores.sort()
    median = scores[len(scores) // 2]
    print("correlation: median %.4f, lowest %.4f" % (median, scores[0]))
    if args.limit is not None:
        ok = median >= args.limit
        print("ok" if ok else "FAIL: below the limit")
        return 0 if ok else 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
