#!/usr/bin/env python3
"""Pack the standalone GameCube DOL and an external Lua chunk into a test disc.

The apploader and bi2 block come from the user's local disc extraction. The
generated GCM stays under ignored build/ and must never be committed.
"""

from pathlib import Path
import struct


ROOT = Path(__file__).resolve().parents[2]
SYS = ROOT / "extracted/GEAE8P/sys"
OUT = ROOT / "build/lua/gc"


def aligned(value):
    return (value + 31) & ~31


def pack_disc(apploader, bi2, dol, chunk, enabled):
    dol_offset = aligned(0x2440 + len(apploader))
    fst_offset = aligned(dol_offset + len(dol))
    names = [b"probe.luac"] if not enabled else [b"lua.enable", b"probe.luac"]
    string_table = b"".join(name + b"\0" for name in names)
    entry_count = 1 + len(names)
    fst_size = entry_count * 12 + len(string_table)
    chunk_offset = aligned(fst_offset + fst_size)
    end = aligned(max(chunk_offset + len(chunk), fst_offset + 2048))
    disc = bytearray(end)
    disc[:6] = b"LUA001"
    disc[0x20:0x20 + len(b"Lua bytecode probe")] = b"Lua bytecode probe"
    struct.pack_into(">I", disc, 0x1C, 0xC2339F3D)
    struct.pack_into(">IIII", disc, 0x420, dol_offset, fst_offset, fst_size, fst_size)
    disc[0x440:0x2440] = bi2
    disc[0x2440:0x2440 + len(apploader)] = apploader
    disc[dol_offset:dol_offset + len(dol)] = dol
    struct.pack_into(">III", disc, fst_offset, 0x01000000, 0, entry_count)
    name_offset = 0
    for index, name in enumerate(names, 1):
        struct.pack_into(">III", disc, fst_offset + index * 12, name_offset,
                         chunk_offset, len(chunk) if name == b"probe.luac" else 0)
        name_offset += len(name) + 1
    disc[fst_offset + entry_count * 12:fst_offset + fst_size] = string_table
    disc[chunk_offset:chunk_offset + len(chunk)] = chunk
    path = OUT / ("gc_disc_probe.gcm" if enabled else "gc_disc_probe_disabled.gcm")
    path.write_bytes(disc)
    print("GameCube Lua disc probe: %s (%d bytes, chunk at 0x%x)" %
          (path.relative_to(ROOT), len(disc), chunk_offset))


def main():
    apploader = (SYS / "apploader.img").read_bytes()
    bi2 = (SYS / "bi2.bin").read_bytes()
    dol = (OUT / "gc_disc_probe.dol").read_bytes()
    chunk = (OUT / "probe.ppc32.luac").read_bytes()
    if len(bi2) != 0x2000 or len(apploader) < 0x20 or len(chunk) < 18:
        raise SystemExit("Invalid local disc system files or Lua chunk")
    pack_disc(apploader, bi2, dol, chunk, True)
    pack_disc(apploader, bi2, dol, chunk, False)


if __name__ == "__main__":
    main()
