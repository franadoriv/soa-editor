#!/usr/bin/env python3
"""Cook Lua and build standalone GameCube probes with devkitPro's container."""

import argparse
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
IMAGE = "devkitpro/devkitppc@sha256:04bab308c032848c1ca5a09c02b4aaa4d505efd7996aab05b9a4eb15231b2868"
def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", default="tools/lua/gc_probe.lua",
                        help="repository-relative Lua source (default: synthetic probe)")
    parser.add_argument("--disc-only", action="store_true",
                        help="update the external chunk without relinking the GameCube DOL")
    args = parser.parse_args()
    source = Path(args.source)
    if source.is_absolute() or not (ROOT / source).resolve().is_relative_to(ROOT) or not (ROOT / source).is_file():
        raise SystemExit("--source must name an existing file inside this repository")
    cooker = ["tools/lua/build_cooker.py", "ppc32", source.as_posix(),
              "build/lua/gc/probe.ppc32.luac"]
    if not args.disc_only and not shutil.which("docker"):
        raise SystemExit("Docker is required for the GameCube toolchain")
    if os.name == "nt":
        if not shutil.which("wsl"):
            raise SystemExit("WSL Ubuntu-24.04 is required for the PPC32 cooker")
        linux_root = "/mnt/%s/%s" % (ROOT.drive[0].lower(), "/".join(ROOT.parts[1:]))
        script = "cd %s && python3 %s" % (
            shlex.quote(linux_root), " ".join(shlex.quote(word) for word in cooker)
        )
        subprocess.run(["wsl", "-d", "Ubuntu-24.04", "--", "bash", "-lc", script],
                       cwd=ROOT, check=True)
    else:
        subprocess.run([sys.executable, *cooker], cwd=ROOT, check=True)
    if not args.disc_only:
        # one container for both steps: each start costs seconds
        subprocess.run(["docker", "run", "--rm", "--mount", f"type=bind,source={ROOT},target=/work",
                        "-w", "/work", "--entrypoint", "/bin/sh", IMAGE, "-c",
                        "python3 tools/lua/build_gc_runtime.py && python3 tools/lua/build_gc_probe.py"],
                       cwd=ROOT, check=True)
    subprocess.run([sys.executable, "tools/lua/build_gc_disc.py"], cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
