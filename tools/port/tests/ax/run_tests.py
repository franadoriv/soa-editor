#!/usr/bin/env python3
"""Tests of the sound processor's mixer (port/host/ax.c), on its own: no port build, no game run.

    python3 tools/port/tests/ax/run_tests.py [--cc COMPILER] [--sanitize] [--disc FILE.dsp]

test_ax.c builds command lists the way MusyX does and checks voices, loops, resampling, ramps, the
per-millisecond updates, the auxiliary buses, several studios and malformed lists. test_music.c plays a
music file of the user's extracted disc through a voice set up as MusyX sets a one-shot ADPCM voice,
and reference.py, a decoder that shares nothing with ax.c, must give the same samples.

Any C99 compiler works (Windows: "C:/Program Files/LLVM/bin/clang.exe"). Binaries, decoded audio and
logs go to build/port/tests/ax. The disc file is read where it is; nothing of it is copied elsewhere.
"""
import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

from reference import compare, header

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
WORK = ROOT / "build" / "port" / "tests" / "ax"
MIXER = ROOT / "port" / "host"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--cc", default="cc")
    parser.add_argument("--disc", type=Path, default=ROOT / "build/disc-extract/files/sound/m01_L.dsp")
    parser.add_argument("--sanitize", action="store_true", help="build with AddressSanitizer")
    args = parser.parse_args()
    WORK.mkdir(parents=True, exist_ok=True)
    summary = dict(compiler=args.cc, sanitized=args.sanitize, header=header(args.disc), tests={})
    start = time.monotonic()
    flags = ["-std=c99", "-Wall", "-Wextra", "-Werror", "-Wconversion", "-Wshadow", "-pedantic",
             "-O0", "-g", "-D_CRT_SECURE_NO_WARNINGS", "-I", MIXER]
    if args.sanitize:
        flags += ["-fsanitize=address", "-fno-omit-frame-pointer"]
    suffix = "_asan" if args.sanitize else ""
    binary = ".exe" if os.name == "nt" else ""
    with (WORK / f"tests{suffix}.log").open("w", encoding="utf-8") as log:
        def run(command):
            result = subprocess.run([str(x) for x in command], cwd=HERE, capture_output=True, text=True)
            log.write("COMMAND: " + " ".join(str(x) for x in command) + "\n")
            log.write(result.stdout + result.stderr)
            log.flush()
            if result.returncode:
                print(result.stdout + result.stderr, file=sys.stderr)
                raise RuntimeError(f"exit {result.returncode}: {command[0]}")
            return result.stdout

        for name in ("test_ax", "test_music"):
            run([args.cc, *flags, MIXER / "ax.c", HERE / f"{name}.c", "-o", WORK / f"{name}{suffix}{binary}"])
        synthetic = run([WORK / f"test_ax{suffix}{binary}"])
        print(synthetic.strip())
        summary["tests"]["synthetic"] = synthetic.strip().splitlines()[-1]
        cases = [("unity_polyphase_fallback", 0x10000, 0), ("unity_no_src", 0x10000, 2),
                 ("music_pitch_polyphase_fallback", 0xb060, 0), ("linear_1_5", 0x18000, 1)]
        for name, ratio, mode in cases:
            output = WORK / f"{name}.be16-stereo"
            metadata = json.loads(run([WORK / f"test_music{suffix}{binary}", args.disc, output, f"{ratio:x}", mode]))
            assert metadata["state"] == 0 and metadata["current_address"] == 2
            result = compare(args.disc, output, ratio, mode)
            summary["tests"][name] = dict(driver=metadata, comparison=result)
            print(f"PASS {name}: {result['valid_signal_samples_compared']:,} signal samples, "
                  f"{result['differences']} differences, {result['frame_boundaries_checked']:,} frame seams")
            log.write(name + ": " + json.dumps(result) + "\n")
    summary["seconds"] = round(time.monotonic() - start, 3)
    dest = WORK / f"results{suffix}.json"
    dest.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(f"Results: {dest}")


if __name__ == "__main__":
    main()
