"""Lossless SCT text assembly, fixed-width edits, and wait relocation.

The input is a decompressed SCT file. The directory's raw name slots, every
code word (including unreachable words), and any final partial word survive
serialization. No game content is printed or stored in the repository.
"""
import argparse
from dataclasses import dataclass
import re
import struct
import sys

from . import script
from .explorer import REPO, file_path, files, load, source_root


@dataclass(frozen=True)
class Label:
    offset: int
    name_slot: bytes


@dataclass
class SctFile:
    version: tuple[int, int, int, int]
    labels: list[Label]
    words: list[int]
    tail: bytes

    @classmethod
    def from_bytes(cls, data):
        if len(data) < 12:
            raise script.ScriptError('short SCT header')
        version = struct.unpack_from('>4H', data)
        count = struct.unpack_from('>I', data, 8)[0]
        base = 12 + 20 * count
        if base > len(data):
            raise script.ScriptError('directory exceeds file')
        labels = [Label(struct.unpack_from('>I', data, 12 + i * 20)[0],
                        data[16 + i * 20:32 + i * 20]) for i in range(count)]
        code = data[base:]
        nwords = len(code) // 4
        words = list(struct.unpack('>%dI' % nwords, code[:nwords * 4]))
        return cls(version, labels, words, code[nwords * 4:])

    def to_bytes(self):
        if any(len(label.name_slot) != 16 for label in self.labels):
            raise ValueError('label name slots must have 16 bytes')
        head = bytearray(struct.pack('>4HI', *self.version, len(self.labels)))
        for label in self.labels:
            head += struct.pack('>I', label.offset) + label.name_slot
        return bytes(head) + struct.pack('>%dI' % len(self.words), *self.words) + self.tail

    def decoded(self):
        return script.walk(self.words, [label.offset for label in self.labels])

    def to_text(self):
        """One editable, address-anchored line per instruction or raw word run."""
        found, report = self.decoded()
        if report['problems']:
            raise ValueError('script has decode problems')
        lines = ['SCTASM 1', 'version ' + ' '.join(str(x) for x in self.version)]
        lines.extend('label %08x %s' % (item.offset, item.name_slot.hex()) for item in self.labels)
        i = 0
        while i < len(self.words):
            ins = found.get(i)
            if ins is not None:
                raw = ' '.join('%08x' % word for word in self.words[i:ins.end])
                lines.append('ins %08x %d %s ; %s' % (i, ins.op, raw, script.NAMES[ins.op]))
                i = ins.end
            else:
                start = i
                i += 1
                while i < len(self.words) and i not in found and i - start < 8:
                    i += 1
                lines.append('raw %08x %s' %
                             (start, ' '.join('%08x' % word for word in self.words[start:i])))
        lines.append('tail ' + (self.tail.hex() if self.tail else '-'))
        return '\n'.join(lines) + '\n'

    @classmethod
    def from_text(cls, source):
        lines = [(n, line.split(';', 1)[0].strip()) for n, line in enumerate(source.splitlines(), 1)]
        lines = [(n, line) for n, line in lines if line]
        if not lines or lines[0][1] != 'SCTASM 1':
            raise ValueError('expected SCTASM 1 header')
        version = None
        labels = []
        words = []
        records = []
        tail = None
        stage = 0
        for lineno, line in lines[1:]:
            parts = line.split()
            kind = parts[0]
            try:
                if kind == 'version' and stage == 0 and len(parts) == 5:
                    version = tuple(int(x) for x in parts[1:])
                    if any(x < 0 or x > 0xFFFF for x in version):
                        raise ValueError()
                    stage = 1
                elif kind == 'label' and stage == 1 and len(parts) == 3:
                    if not re.fullmatch(r'[0-9a-fA-F]{8}', parts[1]):
                        raise ValueError()
                    if not re.fullmatch(r'[0-9a-fA-F]{32}', parts[2]):
                        raise ValueError()
                    labels.append(Label(int(parts[1], 16), bytes.fromhex(parts[2])))
                elif kind in ('ins', 'raw') and stage in (1, 2):
                    stage = 2
                    minimum = 4 if kind == 'ins' else 3
                    if len(parts) < minimum or not re.fullmatch(r'[0-9a-fA-F]{8}', parts[1]):
                        raise ValueError()
                    start = int(parts[1], 16)
                    if start != len(words):
                        raise ValueError()
                    opcode = int(parts[2]) if kind == 'ins' else None
                    if kind == 'ins' and not 0 <= opcode < script.COUNT:
                        raise ValueError()
                    raw = parts[3:] if kind == 'ins' else parts[2:]
                    if any(not re.fullmatch(r'[0-9a-fA-F]{8}', x) for x in raw):
                        raise ValueError()
                    words.extend(int(x, 16) for x in raw)
                    records.append((kind, start, len(words), opcode))
                elif kind == 'tail' and stage in (1, 2) and len(parts) == 2:
                    tail = b'' if parts[1] == '-' else bytes.fromhex(parts[1])
                    if len(tail) > 3:
                        raise ValueError()
                    stage = 3
                else:
                    raise ValueError()
            except ValueError as exc:
                raise ValueError('invalid SCTASM line %d' % lineno) from exc
        if version is None or tail is None:
            raise ValueError('SCTASM requires version and tail')
        image = cls(version, labels, words, tail)
        found, report = image.decoded()
        if report['problems']:
            raise ValueError('assembled script has decode problems')
        for kind, start, end, opcode in records:
            if kind == 'ins':
                ins = found.get(start)
                if ins is None or ins.end != end or ins.op != opcode:
                    raise ValueError('instruction annotation disagrees at word %d' % start)
        return image

    def set_wait_frames(self, word, frames):
        """Edit only a float literal of opcode 16, preserving the file layout."""
        if not isinstance(frames, int) or not 0 <= frames <= 65535:
            raise ValueError('frames must be an integer from 0 to 65535')
        found, report = self.decoded()
        if report['problems']:
            raise ValueError('script has decode problems')
        ins = found.get(word)
        if ins is None or ins.op != 16:
            raise ValueError('word does not start a decoded wait instruction')
        if len(ins.operands) != 1 or ins.operands[0][0] != 'E':
            raise ValueError('wait has an unexpected operand layout')
        _, first, end = ins.operands[0]
        if end - first != 3 or self.words[first] != 0x04000000 or self.words[first + 2] != 0x1D:
            raise ValueError('wait requires a single float literal operand')
        old = self.words[first + 1]
        self.words[first + 1] = struct.unpack('>I', struct.pack('>f', float(frames)))[0]
        _, updated = self.decoded()
        if updated['problems']:
            self.words[first + 1] = old
            raise ValueError('edited script has decode problems')
        return first + 1, old

    def insert_wait_before(self, word, frames):
        """Insert a four-word wait before a decoded wait and relocate known references."""
        if not isinstance(frames, int) or not 0 <= frames <= 65535:
            raise ValueError('frames must be an integer from 0 to 65535')
        literal = struct.unpack('>I', struct.pack('>f', float(frames)))[0]
        return self._splice_wait(word, word, [16, 0x04000000, literal, 0x1D])

    def remove_wait(self, word):
        """Remove a decoded four-word wait and redirect entries to its successor."""
        found, report = self.decoded()
        if report['problems']:
            raise ValueError('script has decode problems')
        ins = found.get(word)
        if (ins is None or ins.op != 16 or ins.end - word != 4 or
                self.words[word + 1] != 0x04000000 or self.words[word + 3] != 0x1D):
            raise ValueError('word is not a four-word wait with a float literal')
        if ins.end >= len(self.words):
            raise ValueError('cannot remove the last instruction')
        return self._splice_wait(word, ins.end, [])

    def _splice_wait(self, start, end, added):
        found, report = self.decoded()
        if report['problems']:
            raise ValueError('script has decode problems')
        if start not in found or found[start].op != 16:
            raise ValueError('word does not start a decoded wait instruction')
        if any(ins.start < start < ins.end for ins in found.values()):
            raise ValueError('cannot splice inside a deferred instruction')
        start_byte, end_byte = start * 4, end * 4
        delta = len(added) - (end - start)

        def map_byte(value, entry=False):
            if value < start_byte:
                return value
            if value == start_byte and entry:
                return value
            if value < end_byte:
                raise ValueError('reference enters the removed instruction')
            return value + delta * 4

        def map_word(value, entry=False):
            return map_byte(value * 4, entry) // 4

        for ins in found.values():
            for pointer in ins.pointers:
                if start_byte <= pointer < end_byte or (added and pointer == start_byte):
                    raise ValueError('data pointer targets the edited instruction')

        words = self.words[:start] + added + self.words[end:]
        labels = [Label(map_byte(item.offset, entry=True), item.name_slot)
                  for item in self.labels]

        def put_relative(origin, target, old, goto=False):
            offset = (target - origin * 4) & 0xFFFFFFFF
            if goto:
                old_swapped = 0x10000 < old < 0xFFFF0000
                candidates = (script.swap(offset), offset) if old_swapped else (offset, script.swap(offset))
                for raw in candidates:
                    runtime = script.swap(raw) if 0x10000 < raw < 0xFFFF0000 else raw
                    if runtime == offset:
                        words[origin] = raw
                        return
                raise ValueError('goto offset cannot be encoded after relocation')
            words[origin] = offset | (old & 3)

        for ins in found.values():
            if start <= ins.start < end:
                continue
            for kind, first, _ in ins.operands:
                if kind == 'R':
                    target = script.relative(first, self.words[first])
                    origin = map_word(first)
                    words[origin] = (map_byte(target) - origin * 4) & 0xFFFFFFFF
                elif kind == 'J':
                    target = script.relative(first, self.words[first] & ~3) // 4
                    if ins.op == 10:
                        if 'goto offset big-endian beyond 64 KiB: the runtime swap misreads it' in ins.notes:
                            raise ValueError('cannot relocate a misread goto offset')
                        target = ins.targets[0]
                    put_relative(map_word(first), map_word(target, entry=True) * 4,
                                 self.words[first], goto=ins.op == 10)
                elif kind == 'case':
                    origin = first + 1
                    target = script.relative(origin, self.words[origin] & ~3) // 4
                    put_relative(map_word(origin), map_word(target, entry=True) * 4,
                                 self.words[origin])
        result = SctFile(self.version, labels, words, self.tail)
        _, updated = result.decoded()
        if updated['problems']:
            raise ValueError('relocated script has decode problems')
        return result


def output_path(relative):
    base = REPO / 'build' / 'sct-poc'
    if base.resolve() != base or not base.resolve().is_relative_to(REPO):
        raise ValueError('build/sct-poc must not be redirected')
    out = (base / relative).resolve()
    if out == base or not out.is_relative_to(base):
        raise ValueError('output must stay inside build/sct-poc')
    if out.exists():
        raise ValueError('output exists: %s' % out)
    out.parent.mkdir(parents=True, exist_ok=True)
    return out


def text_input_path(relative):
    base = REPO / 'build' / 'sct-poc'
    if base.resolve() != base or not base.resolve().is_relative_to(REPO):
        raise ValueError('build/sct-poc must not be redirected')
    path = (base / relative).resolve()
    if not path.is_relative_to(base) or not path.is_file():
        raise ValueError('input must be a file under build/sct-poc')
    return path


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', help='extracted root/files directory or disc image')
    sub = parser.add_subparsers(dest='command', required=True)
    check = sub.add_parser('check', help='compare decoded SCT bytes with their reassembled bytes')
    check.add_argument('--glob', default='*.sct')
    export = sub.add_parser('export', help='write an editable text assembly under build/sct-poc')
    export.add_argument('file', help='SCT path relative to the extracted files directory')
    export.add_argument('--out', required=True, help='relative output path under build/sct-poc')
    assemble = sub.add_parser('assemble', help='assemble a text file from build/sct-poc')
    assemble.add_argument('file', help='relative text path under build/sct-poc')
    assemble.add_argument('--out', required=True, help='relative SCT output path under build/sct-poc')
    insert = sub.add_parser('insert-wait', help='insert a wait in a text assembly and relocate references')
    insert.add_argument('file', help='relative text path under build/sct-poc')
    insert.add_argument('--word', type=int, required=True, help='decoded wait before which to insert')
    insert.add_argument('--frames', type=int, required=True)
    insert.add_argument('--out', required=True, help='relative text output path under build/sct-poc')
    remove = sub.add_parser('remove-wait', help='remove a four-word wait from a text assembly')
    remove.add_argument('file', help='relative text path under build/sct-poc')
    remove.add_argument('--word', type=int, required=True, help='decoded wait to remove')
    remove.add_argument('--out', required=True, help='relative text output path under build/sct-poc')
    edit = sub.add_parser('set-wait', help='change one fixed-width wait literal in a decoded SCT')
    edit.add_argument('file', help='SCT path relative to the extracted files directory')
    edit.add_argument('--word', type=int, required=True, help='instruction word index in code region')
    edit.add_argument('--frames', type=int, required=True)
    edit.add_argument('--out', required=True, help='relative output path under build/sct-poc')
    args = parser.parse_args(argv)
    try:
        if args.command in ('assemble', 'insert-wait', 'remove-wait'):
            image = SctFile.from_text(text_input_path(args.file).read_text(encoding='ascii'))
            out = output_path(args.out)
            if args.command == 'assemble':
                out.write_bytes(image.to_bytes())
                print('%s: assembled %d code words' % (out.relative_to(REPO), len(image.words)))
            else:
                edited = (image.insert_wait_before(args.word, args.frames)
                          if args.command == 'insert-wait' else image.remove_wait(args.word))
                out.write_text(edited.to_text(), encoding='ascii', newline='\n')
                print('%s: relocated %d code words' % (out.relative_to(REPO), len(edited.words)))
            return 0
        if not args.root:
            raise ValueError('--root is required for this command')
        root = source_root(args.root)
        if args.command == 'check':
            count = 0
            for path in files(root, args.glob):
                if path.suffix.lower() != '.sct':
                    continue
                original, _ = load(path)
                image = SctFile.from_bytes(original)
                rebuilt = SctFile.from_text(image.to_text()).to_bytes()
                if rebuilt != original:
                    raise ValueError('round-trip mismatch: %s' % path.relative_to(root))
                count += 1
            if count == 0:
                raise ValueError('no SCT files selected')
            print('%d SCT files: byte-identical text round-trip' % count)
        elif args.command == 'export':
            path = file_path(root, args.file)
            if path.suffix.lower() != '.sct':
                raise ValueError('export requires an SCT file')
            image = SctFile.from_bytes(load(path)[0])
            out = output_path(args.out)
            out.write_text(image.to_text(), encoding='ascii', newline='\n')
            print('%s: exported %d code words' % (out.relative_to(REPO), len(image.words)))
        else:
            path = file_path(root, args.file)
            if path.suffix.lower() != '.sct':
                raise ValueError('set-wait requires an SCT file')
            original, _ = load(path)
            image = SctFile.from_bytes(original)
            changed_word, _ = image.set_wait_frames(args.word, args.frames)
            rebuilt = image.to_bytes()
            if len(rebuilt) != len(original):
                raise ValueError('edit changed file size')
            code_base = 12 + 20 * len(image.labels)
            changed_at = code_base + 4 * changed_word
            if rebuilt[:changed_at] != original[:changed_at] or rebuilt[changed_at + 4:] != original[changed_at + 4:]:
                raise ValueError('edit changed bytes outside the operand')
            out = output_path(args.out)
            out.write_bytes(rebuilt)
            print('%s: changed wait operand at code word %d' % (out.relative_to(REPO), changed_word))
        return 0
    except (ValueError, OSError, struct.error) as exc:
        print('error: %s' % exc, file=sys.stderr)
        return 2


if __name__ == '__main__':
    raise SystemExit(main())
