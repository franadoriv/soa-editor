#!/usr/bin/env python3
"""Run the automatic opening through to the title screen without controller input."""
import argparse
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]


def main():
    platform = "port-win" if os.name == "nt" else "port-macos" if sys.platform == "darwin" else "port"
    name = "soal.exe" if os.name == "nt" else "soal"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path, nargs="?", default=ROOT / "build" / platform / name)
    binary = parser.parse_args().binary.resolve()

    env = {key: value for key, value in os.environ.items() if not key.startswith("SOAL_")}
    env.update(SOAL_WINDOW="0", SOAL_CARD="none", SOAL_FRAMES="9001", SOAL_TRACE="dvd")
    run = subprocess.run([str(binary)], cwd=ROOT, env=env, timeout=120,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    opening = run.stdout.find(": field/me299a.sct ")
    later_scene = run.stdout.find(": field/a299a31b.mld ", opening + 1)
    title = run.stdout.find(": title/title0.mld ", later_scene + 1)
    if run.returncode != 0 or not 0 <= opening < later_scene < title:
        print(run.stdout, end="")
        raise SystemExit("FAIL: the automatic opening did not reach the title screen")
    print("OK: the automatic opening reached the title screen without controller input")


if __name__ == "__main__":
    main()
