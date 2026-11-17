#!/usr/bin/env python3
"""Check that a WAV file the port wrote (SOAL_WAV) contains a piece of the game's streamed music.

    python3 tools/port/tests/music_check.py OUT.wav LEFT.dsp RIGHT.dsp [--pitch N]

The music files on the disc are pairs of mono DSP-ADPCM files (sound/mNN_L.dsp, sound/mNN_R.dsp: a
96-byte header with the sample count, the rate and sixteen predictor coefficients, then 8-byte frames
of one predictor/scale byte and fourteen 4-bit samples). This decodes both with a plain decoder that
shares nothing with the port, resamples them to the port's 32 kHz the way MusyX sets a stream's pitch
(a 16.16 ratio; see --pitch), finds where the piece starts in the WAV, and reports for windows along
the piece how well the port's output follows the reference: the correlation (1.0 is the same signal),
the gain, and the drift of the best alignment in samples.

Nothing of the disc is copied: the files are read where the user extracted them. No libraries needed.
"""

import argparse
import array
import math
import struct
import sys
import wave
from pathlib import Path


def decode(path, limit):
    """The first `limit` samples of a DSP-ADPCM file, and its sample rate."""
    data = Path(path).read_bytes()
    count, _, rate = struct.unpack_from(">III", data, 0)
    coefficients = struct.unpack_from(">16h", data, 28)
    previous, older = struct.unpack_from(">hh", data, 64)
    out = array.array("h")
    count = min(count, limit)
    at = 96
    while len(out) < count and at + 8 <= len(data):
        head = data[at]
        scale, a, b = 1 << (head & 15), coefficients[(head >> 4) * 2], coefficients[(head >> 4) * 2 + 1]
        for byte in data[at + 1:at + 8]:
            for nibble in (byte >> 4, byte & 15):
                value = ((nibble - 16 if nibble >= 8 else nibble) * scale * 2048 + a * previous + b * older + 1024) >> 11
                value = max(-32768, min(32767, value))
                out.append(value)
                older, previous = previous, value
        at += 8
    return out[:count], rate


def resample(samples, ratio, count):
    """Linear interpolation at a 16.16 step, as the port's sound processor does it."""
    out, phase = array.array("f"), 0
    for _ in range(count):
        index, fraction = phase >> 16, phase & 0xFFFF
        if index + 1 >= len(samples):
            break
        out.append(samples[index] + (samples[index + 1] - samples[index]) * fraction / 65536.0)
        phase += ratio
    return out


def correlation(a, b):
    """Normalized correlation of two equally long sequences, and the gain that maps b onto a.

    Means are removed first: MusyX leaves a constant of up to 159 on a bus after a voice ends (its
    depop fade, DoDepopFade in hw_dspctrl.c, stops below 160), which is not part of the music."""
    mean_a, mean_b = sum(a) / len(a), sum(b) / len(b)
    a, b = [x - mean_a for x in a], [y - mean_b for y in b]
    dot = sum(x * y for x, y in zip(a, b))
    aa, bb = sum(x * x for x in a), sum(y * y for y in b)
    if aa == 0 or bb == 0:
        return 0.0, 0.0
    return dot / math.sqrt(aa * bb), dot / bb


def best_lag(signal, reference, start, around, reach, step=1):
    """The offset into `signal` near `around` where reference[start:] fits best."""
    best = (-2.0, around, 0.0)
    for lag in range(max(0, around - reach), around + reach + 1, step):
        part = signal[lag:lag + len(reference) - start]
        if len(part) < len(reference) - start:
            break
        score, gain = correlation(part, reference[start:])
        if score > best[0]:
            best = (score, lag, gain)
    return best


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("wav")
    parser.add_argument("left")
    parser.add_argument("right")
    parser.add_argument("--pitch", type=int, default=0,
                        help="the stream's 16.16 step; default: MusyX's for the file's rate (hwSetPitch)")
    parser.add_argument("--seconds", type=float, default=20.0, help="how much of the piece to follow")
    args = parser.parse_args()

    with wave.open(args.wav, "rb") as handle:
        rate, frames = handle.getframerate(), handle.getnframes()
        mixed = array.array("h")
        mixed.frombytes(handle.readframes(frames))
    if sys.byteorder == "big":
        mixed.byteswap()
    out = [mixed[0::2], mixed[1::2]]
    print("%s: %.2f s at %d Hz" % (args.wav, frames / rate, rate))

    reference, pitch = [], args.pitch
    for path in (args.left, args.right):
        samples, source_rate = decode(path, int(args.seconds * 48000))
        if not pitch:  # MusyX: the rate as 4.12 against 32 kHz, cut to an integer, times 16
            pitch = int(source_rate / rate * 4096) * 16
        reference.append(resample(samples, pitch, int(args.seconds * rate)))
        print("%s: %d Hz, step %d/65536" % (Path(path).name, source_rate, pitch))

    # Find the piece: a coarse search with every eighth sample, then a fine one. The window starts a
    # second into the piece, past a quiet opening.
    window, skip = rate // 2, rate
    probe = reference[0][skip:skip + window]
    coarse_signal, coarse_probe = out[0][::8], probe[::8]
    score, lag, _ = best_lag(coarse_signal, coarse_probe, 0, len(coarse_signal) // 2, len(coarse_signal) // 2)
    score, lag, _ = best_lag(out[0], probe, 0, lag * 8, 16)
    start = lag - skip
    print("the piece starts %.3f s into the recording (correlation %.3f there)" % (start / rate, score))
    if score < 0.5:
        print("FAIL: the reference does not appear in the recording")
        return 1

    worst = 1.0
    for channel, name in enumerate(("left", "right")):
        for second in range(1, int(min(args.seconds, (frames - start) / rate)) - 1, 3):
            at = second * rate
            probe = reference[channel][at:at + window]
            if len(probe) < window:
                break
            score, lag, gain = best_lag(out[channel], probe, 0, start + at, 40)
            worst = min(worst, score)
            print("%-5s %2d s: correlation %.4f, gain %.3f, drift %+d samples" % (name, second, score, gain, lag - start - at))
    print("%s: lowest correlation %.4f" % ("OK" if worst > 0.98 else "FAIL", worst))
    return 0 if worst > 0.98 else 1


if __name__ == "__main__":
    sys.exit(main())
