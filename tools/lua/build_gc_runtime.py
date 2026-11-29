#!/usr/bin/env python3
"""Build the parser-free Lua core with devkitPPC for a separate GameCube mod.

Run inside the pinned devkitPro devkitppc container with this repository mounted
at /work. Outputs stay in the ignored build/lua/gc directory.
"""

import os
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "extern/lua/src"
OUT = ROOT / "build/lua/gc"
CORE = (
    "lapi lctype ldebug ldo ldump lfunc lgc lmem lobject lopcodes lstate "
    "lstring ltable ltm lundump lvm lzio lauxlib"
).split()
FLAGS = [
    "-O2", "-g", "-std=gnu99", "-Wall", "-Wno-unused-parameter",
    "-DGEKKO", "-DLUA_ANSI", "-mogc", "-mcpu=750", "-meabi", "-mhard-float",
    "-ffunction-sections", "-fdata-sections", "-I", str(SOURCE),
]


def main():
    toolchain = Path(os.environ.get("DEVKITPPC", "/opt/devkitpro/devkitPPC")) / "bin"
    compiler = toolchain / "powerpc-eabi-gcc"
    archiver = toolchain / "powerpc-eabi-ar"
    if not compiler.is_file() or not archiver.is_file():
        raise SystemExit("devkitPPC compiler and archiver are required")
    OUT.mkdir(parents=True, exist_ok=True)
    headers = list(SOURCE.glob("*.h"))
    newest_header = max(path.stat().st_mtime_ns for path in headers)
    objects = []
    built = 0
    for name in [*CORE, "no_parser"]:
        source = ROOT / "tools/lua/no_parser.c" if name == "no_parser" else SOURCE / (name + ".c")
        obj = OUT / (name + ".o")
        objects.append(obj)
        if obj.exists() and obj.stat().st_mtime_ns >= max(source.stat().st_mtime_ns, newest_header):
            continue
        subprocess.run([str(compiler), *FLAGS, "-c", str(source), "-o", str(obj)], check=True)
        built += 1
    archive = OUT / "liblua-gc.a"
    if built or not archive.exists():
        subprocess.run([str(archiver), "rcs", str(archive), *(str(obj) for obj in objects)], check=True)
    print("GameCube Lua runtime: %d objects compiled, %s" % (built, archive.relative_to(ROOT)))


if __name__ == "__main__":
    main()
