"""Find statically named scene transitions in the disc's field scripts.

This is a reference audit, not a proof that an unreferenced scene is unused.
The executable, saves, battle selection and computed transitions can enter a
scene without a literal transition in another SCT file.
"""

import argparse
import collections
import json
from pathlib import Path
import re
import sys

from . import explorer, script


SCENE_FILE = re.compile(r'me[0-9]{3}[a-z]{1,2}\.sct\Z', re.ASCII)
SCENE_STEM = re.compile(r'me[0-9]{3}[a-z]{1,2}\Z', re.ASCII)
MAP_FILE = re.compile(r'a[0-9]{3}[a-z]\.mld\Z', re.ASCII)
DOL_SCENE = re.compile(rb'(?<![A-Za-z0-9_])me[0-9]{3}[a-z]{1,2}\.sct(?![A-Za-z0-9_])',
                       re.ASCII | re.IGNORECASE)
NAMED_TRANSITIONS = {43, 210, 214, 257}
FIXED_TRANSITIONS = {115: 'me002z.sct', 238: 'me099a.sct'}


def destination(raw, offset):
    """Read one NUL-terminated R operand without exposing other game strings."""
    if not 0 <= offset < len(raw):
        return None, 'pointer outside code'
    end = raw.find(b'\0', offset)
    if end < 0:
        return None, 'unterminated name'
    try:
        value = raw[offset:end].decode('ascii').lower()
    except UnicodeDecodeError:
        return None, 'non-ASCII name'
    name = value.rsplit('/', 1)[-1]
    if SCENE_STEM.fullmatch(name) and (name == value or value == 'field/' + name):
        return name + '.sct', None
    if SCENE_FILE.fullmatch(name) and (name == value or value == 'field/' + name):
        return name, None
    return None, 'non-scene name'


def analyze(root):
    field = root / 'field'
    scenes = {p.name.lower(): p for p in field.iterdir()
              if p.is_file() and not p.is_symlink() and SCENE_FILE.fullmatch(p.name.lower())}
    maps = {p.name.lower() for p in field.iterdir()
            if p.is_file() and not p.is_symlink() and MAP_FILE.fullmatch(p.name.lower())}
    dol_path = root.parent / 'sys' / 'main.dol'
    dol_scanned = dol_path.is_file() and not dol_path.is_symlink()
    dol_literals = collections.defaultdict(list)
    if dol_scanned:
        for match in DOL_SCENE.finditer(dol_path.read_bytes()):
            dol_literals[match.group().decode('ascii').lower()].append(match.start())
    incoming = collections.defaultdict(list)
    issues = []
    opcode_counts = collections.Counter()
    for name, path in sorted(scenes.items()):
        try:
            data, _ = explorer.load(path)
            _, labels, words = script.parse_file(data)
            found, check = script.walk(words, [offset for _, offset in labels])
            for word, message in check['problems']:
                issues.append(dict(source=name, word=word, issue=message))
            raw = data[12 + 20 * len(labels):]
            for word, ins in sorted(found.items()):
                if ins.op in FIXED_TRANSITIONS:
                    target, issue = FIXED_TRANSITIONS[ins.op], None
                elif ins.op in NAMED_TRANSITIONS:
                    operands = [o for o in ins.operands if o[0] == 'R']
                    if len(operands) != 1:
                        target, issue = None, 'expected one name operand'
                    else:
                        _, first, _ = operands[0]
                        target, issue = destination(raw, script.relative(first, words[first]))
                else:
                    continue
                opcode_counts[ins.op] += 1
                if issue:
                    issues.append(dict(source=name, word=word, opcode=ins.op, issue=issue))
                elif target not in scenes:
                    issues.append(dict(source=name, word=word, opcode=ins.op,
                                       target=target, issue='target SCT missing'))
                else:
                    incoming[target].append(dict(source=name, word=word, opcode=ins.op))
        except (OSError, ValueError) as exc:
            issues.append(dict(source=name, issue='script decode failed: %s' % exc))
    rows = []
    for name in sorted(scenes):
        refs = incoming[name]
        external = [ref for ref in refs if ref['source'] != name]
        map_name = 'a' + name[2:-4] + '.mld'
        literal_offsets = dol_literals.get(name, [])
        sky_map_variant = name.startswith('me099')
        rows.append(dict(scene=name, battle_script=name.startswith('me5'), map_present=map_name in maps,
                         incoming=refs, external_incoming=len(external),
                         dol_literal_offsets=literal_offsets,
                         generated_sky_map_variant=sky_map_variant,
                         candidate=not external and not literal_offsets and not sky_map_variant))
    return dict(source=str(root), method='literal SCT transitions and DOL strings',
                counts=dict(scripts=len(scenes), maps=len(maps),
                            dol_scanned=dol_scanned,
                            dol_scene_literals=sum(len(v) for v in dol_literals.values()),
                            transition_instructions=sum(opcode_counts.values()),
                            scenes_with_external_incoming=sum(bool(r['external_incoming']) for r in rows),
                            scenes_with_dol_literal=sum(bool(r['dol_literal_offsets']) for r in rows),
                            scenes_without_external_sct_incoming=sum(not r['external_incoming'] for r in rows),
                            no_sct_or_dol_literal=sum(not r['external_incoming'] and
                                                      not r['dol_literal_offsets'] for r in rows),
                            generated_sky_map_variants_without_literal=sum(
                                r['generated_sky_map_variant'] and not r['external_incoming'] and
                                not r['dol_literal_offsets'] for r in rows),
                            unexplained_candidates=sum(r['candidate'] for r in rows),
                            battle_script_candidates=sum(r['candidate'] and r['battle_script'] for r in rows),
                            other_candidates=sum(r['candidate'] and not r['battle_script'] for r in rows),
                            candidates_with_map=sum(r['candidate'] and r['map_present'] for r in rows),
                            issues=len(issues)),
                opcodes=dict(sorted(opcode_counts.items())), scenes=rows, issues=issues,
                limitations=['DOL string presence is not a proof of runtime use.',
                             'Executable references and save entry points are not traced.',
                             'Battle selection and computed transitions are not resolved.',
                             'An SCT reference does not prove its instruction runs in normal play.'])


def markdown_report(result):
    counts = result['counts']
    rows = result['scenes']
    lines = [
        '# Scene reference audit (GEAE8P)', '',
        'This report counts files and references in the supplied disc extraction. '
        'A candidate is not proof that a scene was unused in normal play.', '',
        '| Measure | Count |', '|---|---:|',
        '| SCT scene files | %d |' % counts['scripts'],
        '| Scene transition instructions | %d |' % counts['transition_instructions'],
        '| Scenes with a transition from another SCT | %d |' % counts['scenes_with_external_incoming'],
        '| Scenes without one | %d |' % counts['scenes_without_external_sct_incoming'],
        '| Of those, without a DOL scene-name literal | %d |' % counts['no_sct_or_dol_literal'],
        '| Of those, possible generated sky-map variants | %d |' %
        counts['generated_sky_map_variants_without_literal'],
        '| Remaining unexplained candidates | %d |' % counts['unexplained_candidates'],
        '| Unresolved transition instructions | %d |' % counts['issues'], '',
        '## Transition opcodes', '',
        '| Opcode | Instructions |', '|---:|---:|',
    ]
    lines.extend('| %s | %s |' % (opcode, count)
                 for opcode, count in result['opcodes'].items())
    lines.extend(['', '## DOL literal only IDs', '',
                  ', '.join('`%s`' % row['scene'] for row in rows
                            if not row['external_incoming'] and row['dol_literal_offsets']), '',
                  '## Unexplained scene IDs', '',
        '| ID | Matching map file |', '|---|---|',
    ])
    for row in rows:
        if row['candidate']:
            lines.append('| `%s` | %s |' % (row['scene'], 'yes' if row['map_present'] else 'no'))
    lines.extend(['', '## Possible generated sky-map variants without a literal reference', '',
                  'For scene number 99, `mapInitSceneAndLoadScript` sets the part from the '
                  'sky-map state before formatting the SCT path. This establishes a loading '
                  'route; it does not prove that every state value occurs in normal play.', '',
                  ', '.join('`%s`' % row['scene'] for row in rows
                            if row['generated_sky_map_variant'] and not row['external_incoming']
                            and not row['dol_literal_offsets']), '',
                  '## Unresolved transitions', '',
                  '| Source | Word | Opcode | Target | Issue |', '|---|---:|---:|---|---|'])
    for issue in result['issues']:
        lines.append('| `%s` | %s | %s | %s | %s |' %
                     (issue['source'], issue.get('word', ''), issue.get('opcode', ''),
                      '`%s`' % issue['target'] if issue.get('target') else '', issue['issue']))
    lines.extend(['', '## Limits', '',
                  '- A DOL string or SCT transition can belong to an unreachable branch.',
                  '- Other executable-generated paths, saved state and runtime conditions are not resolved.',
                  '- A save restores a scene reached earlier; it does not itself establish a new entry path.',
                  ''])
    return '\n'.join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', required=True, help='extracted directory or disc image')
    parser.add_argument('--report', help='JSON path relative to extracted/assets-output')
    parser.add_argument('--markdown', help='Markdown path relative to extracted/assets-output')
    args = parser.parse_args(argv)
    try:
        root = explorer.source_root(args.root)
        if not (root / 'field').is_dir():
            raise ValueError('field directory is missing')
        result = analyze(root)
        if args.report:
            out = explorer.safe_output(Path(args.report))
            out.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
            print('Report: %s' % out)
        if args.markdown:
            out = explorer.safe_output(Path(args.markdown))
            out.write_text(markdown_report(result), encoding='utf-8')
            print('Markdown: %s' % out)
        print(json.dumps(result['counts'], indent=2))
        print('Candidates are not confirmed unused scenes.')
        return 1 if result['issues'] else 0
    except (OSError, ValueError) as exc:
        print('scene audit: %s' % exc, file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
