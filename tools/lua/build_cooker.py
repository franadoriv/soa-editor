#!/usr/bin/env python3
"""Build a 32-bit Lua 5.2.4 cooker and optionally compile one source file.

Run in WSL/Linux. The PC target is i386 little-endian; the GameCube bytecode
candidate is PowerPC big-endian and runs under qemu-ppc for cooking. The
PowerPC Linux executable is a development tool, not a GameCube executable.
"""

import argparse
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "extern/lua/src"
CORE = (
    "lapi lcode lctype ldebug ldo ldump lfunc lgc llex lmem lobject "
    "lopcodes lparser lstate lstring ltable ltm lundump lvm lzio lauxlib luac"
).split()
RUNTIME_CORE = [stem for stem in CORE if stem not in {"lcode", "llex", "lparser", "luac"}]
HEADERS = list(SOURCE.glob("*.h"))
HEADERS_NEWEST = max(path.stat().st_mtime_ns for path in HEADERS)
HEADERS_BY_TARGET = {
    "pc32": bytes.fromhex("1b4c7561520001040404080019930d0a1a0a"),
    "ppc32": bytes.fromhex("1b4c7561520000040404080019930d0a1a0a"),
}


def build(target):
    if target == "pc32":
        compiler, flags, runner = "gcc", ["-m32"], []
    else:
        compiler, flags, runner = "powerpc-linux-gnu-gcc", ["-static"], ["qemu-ppc"]
    out = ROOT / "build/lua" / target
    out.mkdir(parents=True, exist_ok=True)
    objects = []
    compiled = 0
    for stem in CORE:
        source = SOURCE / (stem + ".c")
        obj = out / (stem + ".o")
        objects.append(obj)
        if obj.exists() and obj.stat().st_mtime_ns >= max(source.stat().st_mtime_ns, HEADERS_NEWEST):
            continue
        subprocess.run([compiler, *flags, "-O0", "-g", "-DLUA_ANSI", "-I", str(SOURCE),
                        "-c", str(source), "-o", str(obj)], check=True)
        compiled += 1
    binary = out / "luac"
    if compiled or not binary.exists():
        subprocess.run([compiler, *flags, *(str(obj) for obj in objects), "-lm", "-o", str(binary)],
                       check=True)
    print("%s cooker: %d sources compiled, %s" % (target, compiled, binary.relative_to(ROOT)))
    return [*runner, str(binary)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=HEADERS_BY_TARGET)
    parser.add_argument("source", nargs="?", type=Path, help="Lua source file to compile")
    parser.add_argument("output", nargs="?", type=Path, help="bytecode output path")
    parser.add_argument("--runner", action="store_true", help="build the PowerPC ABI test runner")
    args = parser.parse_args()
    if (args.source is None) != (args.output is None):
        parser.error("source and output are required together")
    runner = build(args.target)
    if args.runner:
        if args.target != "ppc32":
            parser.error("--runner requires ppc32")
        out = ROOT / "build/lua/ppc32"
        source = ROOT / "tools/lua/abi_runner.c"
        obj = out / "abi_runner.o"
        subprocess.run(["powerpc-linux-gnu-gcc", "-static", "-O0", "-g", "-DLUA_ANSI",
                        "-I", str(SOURCE), "-c", str(source), "-o", str(obj)], check=True)
        binary = out / "abi_runner"
        parser_stub = ROOT / "tools/lua/no_parser.c"
        stub_obj = out / "no_parser.o"
        subprocess.run(["powerpc-linux-gnu-gcc", "-static", "-O0", "-g", "-DLUA_ANSI",
                        "-I", str(SOURCE), "-c", str(parser_stub), "-o", str(stub_obj)], check=True)
        objects = [out / (stem + ".o") for stem in RUNTIME_CORE]
        subprocess.run(["powerpc-linux-gnu-gcc", "-static", *(str(item) for item in objects),
                        str(obj), str(stub_obj), "-lm", "-o", str(binary)], check=True)
        print("PowerPC ABI runner: %s" % binary.relative_to(ROOT))
    if args.source is not None:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run([*runner, "-o", str(args.output), str(args.source)], check=True)
        header = args.output.read_bytes()[:18]
        if header != HEADERS_BY_TARGET[args.target]:
            raise ValueError("cooked chunk header disagrees with %s ABI" % args.target)
        print("%s chunk: %s (%d bytes)" %
              (args.target, args.output, args.output.stat().st_size))


if __name__ == "__main__":
    main()
