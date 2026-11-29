#!/usr/bin/env python3
"""Report retail DOL call sites relevant to a separate GameCube Lua mod."""

from bisect import bisect_right
from pathlib import Path
import re
import struct


ROOT = Path(__file__).resolve().parents[2]
DOL = ROOT / "orig/GEAE8P/sys/main.dol"
SYMBOLS = ROOT / "config/GEAE8P/symbols.txt"
TARGETS = {"OSGetArenaHi", "OSSetArenaHi", "scptLoad", "scptUnload", "scptUpdate", "scptInitial"}
SYMBOL = re.compile(r"^(\S+) = \.text:0x([0-9A-Fa-f]+); // type:function size:0x([0-9A-Fa-f]+)")


def main():
    functions = []
    addresses = {}
    for line in SYMBOLS.read_text(encoding="utf-8").splitlines():
        match = SYMBOL.match(line)
        if match:
            name, start, size = match.groups()
            functions.append((int(start, 16), int(size, 16), name))
            if name in TARGETS:
                addresses[int(start, 16)] = name
    functions.sort()
    starts = [entry[0] for entry in functions]
    data = DOL.read_bytes()
    header = struct.unpack_from(">57I", data)
    for index in range(7):
        file_offset, base, size = header[index], header[18 + index], header[36 + index]
        if not size:
            continue
        for relative in range(0, size, 4):
            word = struct.unpack_from(">I", data, file_offset + relative)[0]
            if word >> 26 != 18 or not word & 1:
                continue
            displacement = word & 0x03FFFFFC
            if displacement & 0x02000000:
                displacement -= 0x04000000
            pc = base + relative
            destination = displacement if word & 2 else pc + displacement
            target = addresses.get(destination)
            if target is None:
                continue
            position = bisect_right(starts, pc) - 1
            owner = "unknown"
            if position >= 0:
                start, length, name = functions[position]
                if pc < start + length:
                    owner = name
            print("0x%08X: bl %-16s in %s" % (pc, target, owner))


if __name__ == "__main__":
    main()
