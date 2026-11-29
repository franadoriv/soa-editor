"""Compile a small, literal Lua scene subset into a field SCT loop prelude.

This is not a general Lua compiler. The supported calls are synchronous
flag changes and frame waits. Existing labels and code stay in place; the
`loop` directory entry points at appended code that jumps to its old target.
"""

import argparse
import re
import struct

from .explorer import file_path, load, source_root
from . import script
from .sct_roundtrip import Label, SctFile, output_path, text_input_path


FLAG = re.compile(r"scene\.flag\(\s*(\d+)\s*,\s*(true|false)\s*\)")
WAIT = re.compile(r"scene\.wait\(\s*(\d+)\s*\)")
FLAG_COUNT = 0xD58 * 8


def expression(value):
    bits = struct.unpack(">I", struct.pack(">f", float(value)))[0]
    return [0x04000000, bits, 0x1D]


def goto_offset(origin_word, target_byte):
    offset = (target_byte - origin_word * 4) & 0xFFFFFFFF
    for raw in (offset, script.swap(offset)):
        runtime = script.swap(raw) if 0x10000 < raw < 0xFFFF0000 else raw
        if runtime == offset:
            return raw
    raise ValueError("loop target cannot be encoded as a goto offset")


def compile_source(source, template):
    if not isinstance(template, SctFile):
        raise TypeError("template must be an SCT file")
    if template.tail:
        raise ValueError("template has trailing bytes; appending code is not supported")
    words = list(template.words)
    loop_offset = len(words) * 4
    loops = [label for label in template.labels
             if label.name_slot.split(b"\0", 1)[0] == b"loop"]
    if len(loops) != 1:
        raise ValueError("template must have exactly one loop label")
    for line_number, source_line in enumerate(source.splitlines(), 1):
        line = source_line.split("--", 1)[0].strip()
        if not line:
            continue
        flag = FLAG.fullmatch(line)
        wait = WAIT.fullmatch(line)
        if flag:
            index = int(flag[1])
            if index >= FLAG_COUNT:
                raise ValueError("flag index outside game state at line %d" % line_number)
            words.extend([17 if flag[2] == "true" else 18, *expression(index)])
        elif wait:
            frames = int(wait[1])
            if frames > 65535:
                raise ValueError("wait exceeds 65535 frames at line %d" % line_number)
            words.extend([16, *expression(frames)])
        else:
            raise ValueError("unsupported Lua-to-SCT statement at line %d" % line_number)
    words.extend([10, goto_offset(len(words) + 1, loops[0].offset)])
    labels = [Label(loop_offset if label.name_slot.split(b"\0", 1)[0] == b"loop"
                    else label.offset, label.name_slot) for label in template.labels]
    image = SctFile(template.version, labels, words, template.tail)
    _, report = image.decoded()
    if report["problems"]:
        raise ValueError("compiled SCT does not decode: %s" % report["problems"])
    return image


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", help="Lua source under build/sct-poc")
    parser.add_argument("--template", required=True, help="SCT path relative to extracted disc")
    parser.add_argument("--root", help="extracted disc directory")
    parser.add_argument("--out", required=True, help="SCT output path under build/sct-poc")
    args = parser.parse_args(argv)
    root = source_root(args.root or "extracted/GEAE8P")
    template, _ = load(file_path(root, args.template))
    image = SctFile.from_bytes(template)
    source = text_input_path(args.source).read_text(encoding="utf-8")
    image = compile_source(source, image)
    path = output_path(args.out)
    path.write_bytes(image.to_bytes())
    print("compiled %s (%d words)" % (path, len(image.words)))


if __name__ == "__main__":
    main()
