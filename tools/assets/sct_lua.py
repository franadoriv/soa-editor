"""Restricted Lua-syntax listing for byte-exact SCT assembly.

The input grammar is a sequence of literal `sct.*` calls. It is valid Lua
syntax, but this assembler parses it without executing arbitrary Lua code.
"""

import argparse
import re
import struct

from . import script
from .explorer import file_path, files, load, source_root
from .sct_roundtrip import SctFile, output_path, text_input_path


def to_lua(image):
    found, report = image.decoded()
    if report["problems"]:
        raise ValueError("script has decode problems")
    lines = ["-- SCTLIST 1: literal calls; unknown data stays in hexadecimal",
             "sct.version(%s)" % ", ".join(str(item) for item in image.version)]
    lines.extend('sct.label(0x%08x, "%s")' % (item.offset, item.name_slot.hex())
                 for item in image.labels)
    word = 0
    while word < len(image.words):
        instruction = found.get(word)
        if instruction is not None:
            raw = image.words[word:instruction.end]
            frames = None
            if instruction.op == 16 and len(raw) == 4 and raw[0] == 16 and \
                    raw[1] == 0x04000000 and raw[3] == 0x1D:
                value = struct.unpack(">f", struct.pack(">I", raw[2]))[0]
                if 0 <= value <= 65535 and value.is_integer():
                    frame_count = int(value)
                    if struct.unpack(">I", struct.pack(">f", float(frame_count)))[0] == raw[2]:
                        frames = frame_count
            if frames is not None:
                lines.append("sct.wait(0x%08x, %d)" % (word, frames))
            else:
                words = " ".join("%08x" % item for item in raw)
                lines.append('sct.op(0x%08x, %d, "%s") -- %s' %
                             (word, instruction.op, words, script.NAMES[instruction.op]))
            word = instruction.end
        else:
            start = word
            word += 1
            while word < len(image.words) and word not in found and word - start < 8:
                word += 1
            words = " ".join("%08x" % item for item in image.words[start:word])
            lines.append('sct.raw(0x%08x, "%s")' % (start, words))
    lines.append('sct.tail("%s")' % (image.tail.hex() if image.tail else "-"))
    return "\n".join(lines) + "\n"


PATTERNS = {
    "version": re.compile(r"sct\.version\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*\)"),
    "label": re.compile(r'sct\.label\(\s*0x([0-9a-fA-F]{8})\s*,\s*"([0-9a-fA-F]{32})"\s*\)'),
    "wait": re.compile(r"sct\.wait\(\s*0x([0-9a-fA-F]{8})\s*,\s*(\d+)\s*\)"),
    "op": re.compile(r'sct\.op\(\s*0x([0-9a-fA-F]{8})\s*,\s*(\d+)\s*,\s*"([0-9a-fA-F ]+)"\s*\)'),
    "raw": re.compile(r'sct\.raw\(\s*0x([0-9a-fA-F]{8})\s*,\s*"([0-9a-fA-F ]+)"\s*\)'),
    "tail": re.compile(r'sct\.tail\(\s*"(-|[0-9a-fA-F]{2,6})"\s*\)'),
}


def from_lua(source):
    assembly = ["SCTASM 1"]
    for line_number, source_line in enumerate(source.splitlines(), 1):
        line = source_line.split("--", 1)[0].strip()
        if not line:
            continue
        for kind, pattern in PATTERNS.items():
            match = pattern.fullmatch(line)
            if match:
                fields = match.groups()
                if kind == "version":
                    assembly.append("version " + " ".join(fields))
                elif kind == "label":
                    assembly.append("label %s %s" % fields)
                elif kind == "wait":
                    word, frames = fields
                    count = int(frames)
                    if count > 65535:
                        raise ValueError("invalid wait at line %d" % line_number)
                    literal = struct.unpack(">I", struct.pack(">f", float(count)))[0]
                    assembly.append("ins %s 16 00000010 04000000 %08x 0000001d" % (word, literal))
                elif kind == "op":
                    assembly.append("ins %s %s %s" % fields)
                elif kind == "raw":
                    assembly.append("raw %s %s" % fields)
                else:
                    assembly.append("tail %s" % fields[0])
                break
        else:
            raise ValueError("unsupported SCTLIST syntax at line %d" % line_number)
    return SctFile.from_text("\n".join(assembly) + "\n")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", help="extracted disc directory")
    sub = parser.add_subparsers(dest="command", required=True)
    check = sub.add_parser("check", help="verify byte-exact Lua-listing round trips")
    check.add_argument("--glob", default="*.sct")
    export = sub.add_parser("export", help="write a Lua-syntax listing under build/sct-poc")
    export.add_argument("file")
    export.add_argument("--out", required=True)
    assemble = sub.add_parser("assemble", help="assemble a Lua-syntax listing under build/sct-poc")
    assemble.add_argument("file")
    assemble.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    if args.command == "assemble":
        image = from_lua(text_input_path(args.file).read_text(encoding="utf-8"))
        path = output_path(args.out)
        path.write_bytes(image.to_bytes())
        print("assembled %s" % path)
        return
    root = source_root(args.root or "extracted/GEAE8P")
    if args.command == "export":
        data, _ = load(file_path(root, args.file))
        path = output_path(args.out)
        path.write_text(to_lua(SctFile.from_bytes(data)), encoding="utf-8")
        print("exported %s" % path)
        return
    count = 0
    for path in files(root, args.glob):
        data, _ = load(path)
        if from_lua(to_lua(SctFile.from_bytes(data))).to_bytes() != data:
            raise ValueError("SCTLIST round trip differs: %s" % path.relative_to(root))
        count += 1
    print("%d Lua-syntax SCT listings round-tripped byte for byte" % count)


if __name__ == "__main__":
    main()
