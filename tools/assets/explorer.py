"""Run with `python -m tools.assets.explorer --help` from the repository."""
import argparse
import collections
import hashlib
import json
from pathlib import Path
import subprocess
import struct
import sys

from tools.recon.aklz import decompress
from . import formats, pixels, script
from .audio import write_wav

REPO = Path(__file__).resolve().parents[2]
OUTPUT = REPO / 'extracted' / 'assets-output'


def safe_output(relative):
    """Every output is confined to the repository's ignored extracted folder.

    Resolve existing parents before creating anything; this rejects traversal
    and symlink/junction escapes, including an extracted folder redirected away
    from this repository. Never overwrite an existing artifact.
    """
    base = OUTPUT.resolve()
    expected = REPO / 'extracted' / 'assets-output'
    if base != expected or not base.is_relative_to(REPO):
        raise ValueError('output root must not be redirected')
    out = (base / relative).resolve()
    if out == base or not out.is_relative_to(base):
        raise ValueError('output must stay inside extracted/assets-output')
    if out.exists():
        raise ValueError('output exists: %s' % out)
    out.parent.mkdir(parents=True, exist_ok=True)
    return out


def source_root(value):
    root = Path(value).resolve()
    if root.is_file():
        if root.suffix.lower() not in ('.rvz', '.iso', '.gcm', '.gcz', '.ciso'):
            raise ValueError('--root requires an extracted directory or disc image')
        identity = '%s:%d:%d' % (root, root.stat().st_size, root.stat().st_mtime_ns)
        key = hashlib.sha256(identity.encode()).hexdigest()[:16]
        dest = REPO / 'extracted' / 'assets-input' / key
        if dest.resolve() != dest:
            raise ValueError('disc cache must not be redirected')
        marker = dest / '.extraction-complete'
        if not marker.exists():
            tool = REPO / 'tools' / 'bin' / 'nodtool-windows-x86_64.exe'
            if not tool.is_file():
                raise ValueError('nodtool is required for image input; use an extracted copy instead')
            print('Extracting disc to %s' % dest.relative_to(REPO), file=sys.stderr)
            subprocess.run([str(tool), 'extract', '-q', str(root), str(dest)], cwd=REPO,
                           stdin=subprocess.DEVNULL, check=True)
            marker.write_text(identity, encoding='utf-8')
        root = dest
    if (root / 'files').is_dir():
        root = root / 'files'
    if not root.is_dir():
        raise ValueError('source directory does not exist')
    return root


def file_path(root, value):
    path = (root / value).resolve()
    if not path.is_relative_to(root) or not path.is_file():
        raise ValueError('file must be inside the source directory')
    return path


def files(root, pattern):
    for path in sorted(root.rglob('*')):
        if path.is_symlink():
            continue
        if path.is_file() and path.resolve().is_relative_to(root) and path.match(pattern):
            yield path


def load(path):
    data = path.read_bytes()
    size = len(data)
    used = size
    compressed = data.startswith(b'AKLZ')
    if compressed:
        data, used = decompress(data)
    return data, dict(stored_size=size, decoded_size=len(data), aklz=compressed,
                      consumed=used, exact_input=used == size)


def verify(root, pattern='*'):
    counts = collections.defaultdict(collections.Counter)
    tags, texture_formats, texture_flags = collections.Counter(), collections.Counter(), collections.Counter()
    errors, resource_errors = [], []
    nested = collections.Counter()
    relocations, nodes, pairs = 0, 0, 0
    model_blocks = 0

    def count_blocks(structure):
        return (len(structure.get('fields', {}).get('model_blocks', [])) +
                sum(count_blocks(e['structure']) for e in structure.get('entries', []) if 'structure' in e))
    for path in files(root, pattern):
        ext = path.suffix.lower() or '(none)'
        row = counts[ext]
        row['files'] += 1
        rel = path.relative_to(root).as_posix()
        try:
            data, meta = load(path)
            row['stored_bytes'] += meta['stored_size']
            row['decoded_bytes'] += len(data)
            if meta['aklz']:
                row['aklz'] += 1
                row['aklz_exact'] += meta['exact_input']
                if not meta['exact_input']:
                    errors.append(dict(file=rel, stage='AKLZ', error='unconsumed input'))
            try:
                parsed = formats.parse(data, ext)
                row['parsed'] += 1
                row['coverage: ' + parsed['coverage']] += 1
                row['entries'] += len(parsed['entries'])
                model_blocks += count_blocks(parsed)
                for e in parsed['entries']:
                    if 'structure' in e:
                        nested[e['structure']['type']] += 1
            except (ValueError, struct.error) as exc:
                row['failed'] += 1
                errors.append(dict(file=rel, stage='structure', error=str(exc)))
                parsed = {}
            if ext in ('.mld', '.mll', '.mlk', '.sml', '.gvr'):
                if 'chunks' in parsed:
                    chunks, textures, issues = parsed['chunks'], parsed['textures'], parsed['issues']
                else:
                    chunks, textures, issues = formats.scan_resources(data)
                    issues.extend(formats.chunk_details(data, chunks))
                tags.update(c['tag'] for c in chunks)
                relocations += sum(c.get('relocations', 0) for c in chunks)
                nodes += sum(len(c.get('nodes', [])) for c in chunks)
                pairs += sum('resource_offset' in c for c in chunks)
                tags['GVRT'] += len(textures)
                for t in textures:
                    texture_formats[t['format_name']] += 1
                    texture_flags[str(t['flags'])] += 1
                for issue in issues:
                    resource_errors.append(dict(file=rel, **issue))
        except ValueError as exc:
            row['decode_failed'] += 1
            errors.append(dict(file=rel, stage='decode', error=str(exc)))
    return dict(source=str(root), counts=dict(counts), nested=dict(nested), chunks=dict(tags),
                checked_pof_pairs=pairs, checked_relocations=relocations, checked_nodes=nodes,
                checked_model_blocks=model_blocks,
                texture_formats=dict(texture_formats), texture_flags=dict(texture_flags),
                errors=errors, resource_errors=resource_errors)


def export_pngs(path, data, parsed, prefix, mipmaps=False):
    textures = parsed.get('textures', [])
    written = []
    def write(item, label, palette=None):
        rgba = pixels.decode(formats.span(data, item['offset'], item['size']),
                             item['width'], item['height'], item['format'], palette)
        target = safe_output(prefix / label)
        target.write_bytes(pixels.png_bytes(item['width'], item['height'], rgba))
        written.append(str(target.relative_to(REPO)))
    for i, tex in enumerate(textures):
        palette = formats.tpl_palette(data, tex['palette']) if tex['palette'] else None
        for level, item in enumerate(tex['levels'] if mipmaps else tex['levels'][:1]):
            write(dict(item, format=tex['format']), 'texture-%05d-mip-%02d.png' % (i, level), palette)
    if parsed['type'] == 'TPL':
        for item in parsed['entries']:
            palette = formats.tpl_palette(data, item['palette']) if 'palette' in item else None
            write(item, 'image-%03d.png' % item['index'], palette)
    elif parsed['type'] == 'BNR1':
        write(dict(offset=32, size=6144, width=96, height=32, format=5), 'banner.png')
    if not written:
        raise ValueError('no supported textures found')
    return written


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', required=True, help='extracted root/files directory, or image (requires nodtool)')
    sub = parser.add_subparsers(dest='command', required=True)
    ls = sub.add_parser('list', help='list type, stored size, decoded size and compression')
    ls.add_argument('--glob', default='*')
    show = sub.add_parser('show', help='show structure as JSON (never prints game text)')
    show.add_argument('file')
    dec = sub.add_parser('decompress', help='export the decoded file')
    dec.add_argument('file')
    dec.add_argument('--out', required=True, help='path relative to extracted/assets-output')
    exp = sub.add_parser('export', help='export PNG textures or mono DSP WAV')
    exp.add_argument('file')
    exp.add_argument('--out', required=True, help='folder relative to extracted/assets-output')
    exp.add_argument('--mipmaps', action='store_true')
    check = sub.add_parser('verify', help='scan every selected file; write aggregate evidence JSON')
    check.add_argument('--glob', default='*')
    check.add_argument('--report', help='path relative to extracted/assets-output')
    scripts = sub.add_parser('scripts', help='decode every SCT script from its labels; check the bytecode')
    scripts.add_argument('--glob', default='*.sct')
    scripts.add_argument('--report', help='path relative to extracted/assets-output')
    dis = sub.add_parser('disasm', help='list one SCT script (text and names shown by length only)')
    dis.add_argument('file')
    dis.add_argument('--from', dest='first', type=int, help='first code word to list')
    dis.add_argument('--to', dest='last', type=int, help='last code word to list')
    args = parser.parse_args(argv)
    try:
        root = source_root(args.root)
        if args.command == 'list':
            print('TYPE\tSTORED\tDECODED\tCOMPRESSION\tPATH')
            for path in files(root, args.glob):
                with path.open('rb') as stream:
                    head = stream.read(16)
                compressed = head.startswith(b'AKLZ')
                size = path.stat().st_size
                decoded = formats.u32(head, 12) if compressed else size
                print('%s\t%d\t%d\t%s\t%s' % (path.suffix.lower(), size, decoded,
                      'AKLZ' if compressed else 'raw', path.relative_to(root).as_posix()))
        elif args.command == 'verify':
            report = verify(root, args.glob)
            encoded = json.dumps(report, indent=2)
            if args.report:
                safe_output(Path(args.report)).write_text(encoded + '\n', encoding='utf-8')
                print(json.dumps({key: value for key, value in report.items()
                                  if key not in ('errors', 'resource_errors')}, indent=2))
                print('Structure/decode errors: %d; resource errors: %d' %
                      (len(report['errors']), len(report['resource_errors'])))
            else:
                print(encoded)
            return 1 if report['errors'] or report['resource_errors'] else 0
        elif args.command == 'scripts':
            items = ((path.relative_to(root).as_posix(), load(path)[0])
                     for path in files(root, args.glob) if path.suffix.lower() == '.sct')
            report = script.verify_corpus(items)
            summary = {key: value for key, value in report.items() if key not in ('problems', 'opcode_uses')}
            summary['problem_count'] = len(report['problems'])
            if args.report:
                safe_output(Path(args.report)).write_text(json.dumps(report, indent=1) + '\n', encoding='utf-8')
            print(json.dumps(summary, indent=2))
            for name, word, message in report['problems'][:20]:
                print('%s word %d: %s' % (name, word, message))
            return 1 if report['problems'] else 0
        elif args.command == 'disasm':
            path = file_path(root, args.file)
            if path.suffix.lower() != '.sct':
                raise ValueError('disasm requires an SCT file')
            _, labels, words = script.parse_file(load(path)[0])
            print('\n'.join(script.disassemble(words, labels, args.first, args.last)))
        else:
            path = file_path(root, args.file)
            data, meta = load(path)
            if args.command == 'decompress':
                target = safe_output(Path(args.out))
                target.write_bytes(data)
                print(target)
            else:
                parsed = formats.parse(data, path.suffix)
                if args.command == 'show':
                    print(json.dumps(dict(file=args.file, **meta, structure=parsed), indent=2))
                elif path.suffix.lower() == '.dsp':
                    target = safe_output(Path(args.out) / 'audio.wav')
                    write_wav(target, data)
                    print(target)
                else:
                    print('\n'.join(export_pngs(path, data, parsed, Path(args.out), args.mipmaps)))
        return 0
    except (ValueError, OSError, subprocess.CalledProcessError) as exc:
        print('error: %s' % exc, file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
