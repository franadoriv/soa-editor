#!/usr/bin/env python3
"""Build the standalone GameCube Lua probes and check each outcome in Dolphin, unattended.

1. the embedded-chunk DOL and the disc with lua.enable run the sample chunk: OK;
2. the same disc DOL without lua.enable: DISABLED;
3. a failing chunk packed with --disc-only, the DOL's SHA-256 unchanged: FAIL, so the outcome comes from
   the external bytecode and not from the executable; the sample chunk is then packed again.

Windows with WSL, Docker and the local Dolphin under build/tools/dolphin; the desktop must be unlocked.
"""

import argparse
import hashlib
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_gc_probe  # noqa: E402


ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "build/lua/gc"
DOL = OUT / "gc_disc_probe.dol"
FAILING = OUT / "failing.lua"


def build(*extra):
    subprocess.run([sys.executable, "tools/lua/build_gc.py", *extra], cwd=ROOT, check=True)


def digest():
    return hashlib.sha256(DOL.read_bytes()).hexdigest()


def expect(name, wanted):
    state, path = capture_gc_probe.boot(name)
    verdict = "ok" if state == wanted else "FAILED"
    print("%s %s: expected %s, read %s (%s)" % (verdict, name, wanted, state or "no outcome color",
                                               path.relative_to(ROOT)))
    return state == wanted


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-build", action="store_true", help="use the probes already built")
    args = parser.parse_args()
    if not args.no_build:
        build()
    before = digest()
    good = expect("embedded", "ok")
    good &= expect("enabled", "ok")
    good &= expect("disabled", "disabled")
    # the probe opens no standard library; an out-of-range wait is an error of its own API
    FAILING.write_text("scene.wait_retraces(1)\nscene.wait_retraces(0)\nreturn 0\n", encoding="ascii")
    try:
        build("--source", FAILING.relative_to(ROOT).as_posix(), "--disc-only")
        same = digest() == before
        print("%s disc DOL unchanged by --disc-only (SHA-256 %s)" % ("ok" if same else "FAILED", before[:16]))
        good &= same
        good &= expect("enabled", "fail")
    finally:
        build("--disc-only")
    good &= digest() == before
    print("GameCube Lua probe tests: %s" % ("ok" if good else "FAILED"))
    sys.exit(0 if good else 1)


if __name__ == "__main__":
    main()
