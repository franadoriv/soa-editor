#!/usr/bin/env python3
"""Build a standalone GameCube DOL that loads a cooked PowerPC Lua chunk.

Requires build_gc_runtime.py and a PPC32 chunk at build/lua/gc/probe.ppc32.luac.
Run inside the pinned devkitPro devkitppc container.
"""

import os
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "build/lua/gc"
SOURCE = ROOT / "tools/lua/gc_probe.c"
CHUNK = OUT / "probe.ppc32.luac"
HEADER = bytes.fromhex("1b4c7561520000040404080019930d0a1a0a")


def main():
    toolchain = Path(os.environ.get("DEVKITPPC", "/opt/devkitpro/devkitPPC")) / "bin"
    compiler = toolchain / "powerpc-eabi-gcc"
    converter = Path(os.environ.get("DEVKITPRO", "/opt/devkitpro")) / "tools/bin/elf2dol"
    libogc = Path(os.environ.get("DEVKITPRO", "/opt/devkitpro")) / "libogc"
    for required in (compiler, converter, libogc / "lib/cube/libogc.a", OUT / "liblua-gc.a", CHUNK):
        if not required.is_file():
            raise SystemExit("missing GameCube probe input: %s" % required)
    bytes_ = CHUNK.read_bytes()
    if not 18 <= len(bytes_) <= 2 * 1024 * 1024 or bytes_[:18] != HEADER:
        raise SystemExit("PPC32 chunk header or size is invalid")
    include = OUT / "gc_chunk.inc"
    include.write_text(",\n".join(", ".join("0x%02x" % byte for byte in bytes_[i:i + 16])
                                      for i in range(0, len(bytes_), 16)) + "\n", encoding="ascii")
    flags = ["-g", "-O2", "-DGEKKO", "-DLUA_ANSI", "-mogc", "-mcpu=750", "-meabi", "-mhard-float",
             "-ffunction-sections", "-fdata-sections", "-I", str(ROOT / "extern/lua/src"),
             "-I", str(libogc / "include"), "-I", str(OUT)]
    for name, extra_flags in (("gc_probe", []), ("gc_disc_probe", ["-DGC_PROBE_DISC"])):
        obj = OUT / (name + ".o")
        elf = OUT / (name + ".elf")
        dol = OUT / (name + ".dol")
        subprocess.run([str(compiler), *flags, *extra_flags, "-c", str(SOURCE), "-o", str(obj)], check=True)
        subprocess.run([str(compiler), *flags, "-Wl,--gc-sections", "-Wl,-Map," + str(OUT / (name + ".map")),
                        str(obj), str(OUT / "liblua-gc.a"), "-L", str(libogc / "lib/cube"),
                        "-logc", "-lm", "-o", str(elf)], check=True)
        subprocess.run([str(converter), str(elf), str(dol)], check=True)
        print("GameCube Lua probe: %s (%d bytes)" % (dol.relative_to(ROOT), dol.stat().st_size))


if __name__ == "__main__":
    main()
