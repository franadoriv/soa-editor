"""Synthetic checks for the literal scene-reference audit."""

import struct
import tempfile
import unittest
from pathlib import Path

from . import scene_references


def sct(words, tail=b''):
    directory = struct.pack('>I', 0) + bytes(16)
    return (struct.pack('>4HI', 2002, 6, 14, 0, 1) + directory +
            struct.pack('>%dI' % len(words), *words) + tail)


class SceneReferenceTests(unittest.TestCase):
    def test_named_transition_with_name_in_partial_tail(self):
        with tempfile.TemporaryDirectory() as temporary:
            field = Path(temporary) / 'field'
            field.mkdir()
            (field / 'me001a.sct').write_bytes(sct([43, 8, 12], b'me002b.sct\0'))
            (field / 'me002b.sct').write_bytes(sct([12]))
            (field / 'a002b.mld').write_bytes(b'')
            result = scene_references.analyze(Path(temporary))
            rows = {row['scene']: row for row in result['scenes']}
            self.assertEqual(result['counts']['scripts'], 2)
            self.assertEqual(result['counts']['issues'], 0)
            self.assertTrue(rows['me001a.sct']['candidate'])
            self.assertFalse(rows['me002b.sct']['candidate'])
            self.assertTrue(rows['me002b.sct']['map_present'])
            self.assertEqual(rows['me002b.sct']['incoming'],
                             [dict(source='me001a.sct', word=0, opcode=43)])

    def test_missing_target_is_reported_without_inventing_a_scene(self):
        with tempfile.TemporaryDirectory() as temporary:
            field = Path(temporary) / 'field'
            field.mkdir()
            (field / 'me001a.sct').write_bytes(sct([115, 12]))
            result = scene_references.analyze(Path(temporary))
            self.assertEqual(result['counts']['scripts'], 1)
            self.assertEqual(result['counts']['issues'], 1)
            self.assertEqual(result['issues'][0]['target'], 'me002z.sct')

    def test_dol_literal_is_separate_evidence(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            files = root / 'files'
            field = files / 'field'
            field.mkdir(parents=True)
            (field / 'me001a.sct').write_bytes(sct([12]))
            system = root / 'sys'
            system.mkdir()
            (system / 'main.dol').write_bytes(b'\0ME001A.SCT\0')
            result = scene_references.analyze(files)
            self.assertEqual(result['scenes'][0]['dol_literal_offsets'], [1])
            self.assertFalse(result['scenes'][0]['candidate'])

    def test_ship_battle_command_names_its_destination(self):
        with tempfile.TemporaryDirectory() as temporary:
            field = Path(temporary) / 'field'
            field.mkdir()
            (field / 'me001a.sct').write_bytes(sct([210, 8, 12], b'me500a.sct\0'))
            (field / 'me500a.sct').write_bytes(sct([12]))
            result = scene_references.analyze(Path(temporary))
            rows = {row['scene']: row for row in result['scenes']}
            self.assertEqual(result['counts']['issues'], 0)
            self.assertFalse(rows['me500a.sct']['candidate'])
            self.assertEqual(rows['me500a.sct']['incoming'][0]['opcode'], 210)
            self.assertIn('me001a.sct', scene_references.markdown_report(result))

    def test_bare_scene_stem_resolves_to_sct(self):
        with tempfile.TemporaryDirectory() as temporary:
            field = Path(temporary) / 'field'
            field.mkdir()
            (field / 'me544a.sct').write_bytes(sct([210, 8, 12], b'me544a\0'))
            result = scene_references.analyze(Path(temporary))
            self.assertEqual(result['counts']['issues'], 0)
            self.assertEqual(result['scenes'][0]['incoming'][0]['source'], 'me544a.sct')
            self.assertTrue(result['scenes'][0]['candidate'])


if __name__ == '__main__':
    unittest.main()
