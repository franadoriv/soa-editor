#!/usr/bin/env python3
"""Check that the PC port loads an edited SCT from an external directory."""

import os
from pathlib import Path
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT))

from tools.assets.explorer import load, source_root  # noqa: E402
from tools.assets.sct_lua import from_lua, to_lua  # noqa: E402
from tools.assets.sct_roundtrip import SctFile  # noqa: E402


def main():
    source = source_root(os.environ.get("SOAL_DISC", str(ROOT / "build/disc-extract/files")))
    script = source / "field/me299a.sct"
    original, _ = load(script)
    listing = to_lua(SctFile.from_bytes(original))
    edited_listing = None
    for match in re.finditer(r"^sct\.wait\(0x[0-9a-f]{8}, (\d+)\)$", listing, re.MULTILINE):
        frames = int(match[1])
        if 1 <= frames < 1000:
            edited_listing = listing[:match.start(1)] + str(frames + 1) + listing[match.end(1):]
            break
    if edited_listing is None:
        raise ValueError("no suitable wait instruction in the test SCT")

    platform = "port-win" if os.name == "nt" else "port"
    binary = ROOT / "build" / platform / ("soal.exe" if os.name == "nt" else "soal")
    out = ROOT / "build" / platform / "tests" / "sct-override"
    destination = out / "field" / script.name
    destination.parent.mkdir(parents=True, exist_ok=True)
    modified = from_lua(edited_listing).to_bytes()
    if modified == original:
        raise ValueError("edited SCT is byte-identical to source")
    destination.write_bytes(modified)

    env = os.environ.copy()
    env.update(SOAL_SCT_DIR=str(out), SOAL_DISC=str(source), SOAL_CARD="none",
               SOAL_FRAMES="760", SOAL_WINDOW="0", SOAL_TRACE="dvd")
    for key in ("SOAL_PAD", "SOAL_POKE", "SOAL_DUMP", "SOAL_VIDEO", "SOAL_WAV"):
        env.pop(key, None)
    run = subprocess.run([str(binary)], cwd=ROOT, env=env, capture_output=True,
                         text=True, timeout=120)
    log = run.stdout + run.stderr
    (out / "run.log").write_text(log, encoding="utf-8")
    if run.returncode or "DVD: SCT override: field/me299a.sct" not in log or \
            "stopping after 760 frames" not in log:
        raise RuntimeError("SCT override run failed; see %s" % (out / "run.log"))
    print("ok: edited SCT loaded and the PC port completed 760 frames")


if __name__ == "__main__":
    main()
