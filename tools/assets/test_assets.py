"""Synthetic tests only. Run: python -m unittest tools.assets.test_assets -v."""
import struct
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest.mock import patch

from tools.recon.aklz import decompress
from . import formats, pixels, script, sct_roundtrip
from .audio import pcm16
from .explorer import REPO, safe_output, file_path


def aklz(size, stream):
    return b'AKLZ' + bytes(8) + struct.pack('>I', size) + stream


def chunk(tag, body):
    return tag + struct.pack('>I', len(body)) + body


def gvr(fmt=5, flags=0, width=4, height=4, palette=b''):
    data = bytes(pixels.image_size(width, height, fmt))
    return b'GVRT' + struct.pack('<I', len(data) + len(palette) + 8) + struct.pack('>HBBHH', 0, flags, fmt, width, height) + palette + data


class CompressionTests(unittest.TestCase):
    def test_literals(self):
        source = aklz(3, b'\x07abc')
        self.assertEqual(decompress(source), (b'abc', len(source)))

    def test_overlapping_window_copy(self):
        self.assertEqual(decompress(aklz(7, b'\x01a\xee\xf3'))[0], b'a' * 7)

    def test_zero_window_and_final_reference(self):
        source = aklz(2, b'\x00\x00\x00')
        self.assertEqual(decompress(source), (bytes(2), len(source)))

    def test_truncation(self):
        for source in [b'AKLZ', aklz(1, b''), aklz(1, b'\x01'), aklz(1, b'\x00\x00')]:
            with self.subTest(source=source), self.assertRaises(ValueError):
                decompress(source)

    def test_output_limit(self):
        with self.assertRaises(ValueError):
            decompress(aklz(10, b''), max_size=9)


class StructureTests(unittest.TestCase):
    def test_mld_optional_null_lists(self):
        source = struct.pack('>5I', 1, 20, 124, 124, 124) + bytes(108)
        parsed = formats.parse(source, '.mld')
        self.assertEqual(parsed['entries'][0]['models'], [])
        self.assertEqual(parsed['entries'][0]['motions'], [])

    def test_mld_model_block_size(self):
        source = bytearray(160)
        struct.pack_into('>5I', source, 0, 1, 20, 124, 132, 156)
        struct.pack_into('>I', source, 40, 124)
        struct.pack_into('>2I', source, 124, 1, 132)
        struct.pack_into('>4I', source, 132, 16, 24, 0, 0)
        source[148:156] = chunk(b'NJCM', b'')
        self.assertEqual(len(formats.parse_mld(source)['fields']['model_blocks']), 1)
        struct.pack_into('>I', source, 136, 100)
        with self.assertRaises(ValueError):
            formats.parse_mld(source)

    def test_bounded_archive(self):
        source = struct.pack('>4H4I', 1, 0xffff, 1, 0xffff, 7, 24, 4, 0xffffffff) + bytes(4)
        parsed = formats.parse(source, '.sst')
        self.assertEqual(parsed['entries'][0]['offset'], 24)
        with self.assertRaises(ValueError):
            formats.parse(source[:-1], '.sst')

    def test_archive_directory_overlap(self):
        source = struct.pack('>4H4I', 1, 0xffff, 1, 0xffff, 7, 8, 4, 0xffffffff)
        with self.assertRaises(ValueError):
            formats.parse(source, '.mlk')

    def test_std_ignores_stale_runtime_pointer(self):
        source = struct.pack('>4I', 1, 0x8c000000, 1, 0x8c001000) + bytes(24)
        self.assertEqual(formats.parse(source, '.std')['entries'][0]['offset'], 16)

    def test_std_directory_offsets_relative_to_body(self):
        source = struct.pack('>4I', 0x00020004, 0, 0, 36)
        source += struct.pack('>HHIII', 1, 3, 0, 4, 32)
        source += struct.pack('>4I', 0xffffffff, 0, 0, 36) + bytes(4)
        parsed = formats.parse(source, '.std')
        self.assertEqual(len(parsed['entries']), 1)
        self.assertEqual(parsed['entries'][0]['offset'], 48)

    def test_script_relative_code_offset(self):
        source = struct.pack('>4HI', 2002, 6, 14, 0, 1) + bytes(20) + bytes(4)
        parsed = formats.parse(source, '.sct')
        self.assertEqual(parsed['fields']['code_base'], 32)
        self.assertEqual(parsed['entries'][0]['offset'], 32)

    def test_parameter_short_variant(self):
        source = struct.pack('>4I', 0, 32, 1, 556) + b'\xff' * 16 + bytes(1048)
        parsed = formats.parse(source, '.enp')
        self.assertEqual([e['size'] for e in parsed['entries']], [524, 524])

    def test_pof_variable_lengths(self):
        self.assertEqual(formats.pointer_offsets(b'\x40\x41\x80\x40\xc0\x00\x40\x00\0'),
                         [0, 4, 260, 65796])
        with self.assertRaises(ValueError):
            formats.pointer_offsets(b'\x80')

    def test_pof_pointer_validation(self):
        source = chunk(b'NJTL', struct.pack('>II', 8, 0)) + chunk(b'POF0', b'\x40\0\0\0')
        chunks, _, issues = formats.scan_resources(source)
        self.assertFalse(issues)
        self.assertFalse(formats.chunk_details(source, chunks))
        broken = bytearray(source)
        struct.pack_into('>I', broken, 8, 99)
        chunks, _, _ = formats.scan_resources(broken)
        self.assertTrue(formats.chunk_details(broken, chunks))

    def test_texture_sizes_and_unaligned_resources(self):
        source = b'xx' + gvr()
        _, textures, issues = formats.scan_resources(source)
        self.assertEqual(textures[0]['offset'], 2)
        self.assertFalse(issues)
        with self.assertRaises(ValueError):
            formats.gvr(source[:-1], 2)

    def test_embedded_palette_before_pixels(self):
        parsed = formats.gvr(gvr(fmt=8, flags=0x28, width=8, height=8, palette=bytes(32)), 0)
        self.assertEqual(parsed['levels'][0]['offset'], 48)
        self.assertEqual(parsed['palette']['count'], 16)

    def test_mipmap_small_tiles(self):
        body = struct.pack('>HBBHH', 0, 1, 5, 4, 4) + bytes(96)
        parsed = formats.gvr(b'GVRT' + struct.pack('<I', len(body)) + body, 0)
        self.assertEqual([l['width'] for l in parsed['levels']], [4, 2, 1])

    def test_tec_terminator(self):
        self.assertEqual(len(formats.parse(bytes(40) + b'\xff\xfe\xff\xfe', '.tec')['entries']), 2)
        with self.assertRaises(ValueError):
            formats.parse(bytes(44), '.tec')


class PixelTests(unittest.TestCase):
    def test_gx_intensity_replicates_alpha(self):
        self.assertEqual(pixels.decode(bytes([0x12] * 32), 8, 8, 0)[:8], bytes([17] * 4 + [34] * 4))
        self.assertEqual(pixels.decode(bytes([123] * 32), 8, 4, 1)[:4], bytes([123] * 4))

    def test_rgb565_and_alpha(self):
        self.assertEqual(pixels.rgb565(0xf800), (255, 0, 0, 255))
        self.assertEqual(pixels.rgb5a3(0x7fff), (255, 255, 255, 255))
        self.assertEqual(pixels.rgb5a3(0), (0, 0, 0, 0))

    def test_rgba_planes(self):
        source = bytes([128, 255] * 16 + [64, 32] * 16)
        self.assertEqual(pixels.decode(source, 4, 4, 6)[:4], bytes([255, 64, 32, 128]))

    def test_cmpr_gamecube_interpolation(self):
        block = struct.pack('>HH4B', 0xf800, 0, 0xaa, 0xaa, 0xaa, 0xaa)
        self.assertEqual(pixels.decode(block * 4, 8, 8, 14)[:4], bytes([159, 0, 0, 255]))

    def test_indexed_pixels(self):
        palette = [(i, 0, 0, 255) for i in range(16)]
        out = pixels.decode(bytes([0x12] * 32), 8, 8, 8, palette)
        self.assertEqual(out[:8], bytes([1, 0, 0, 255, 2, 0, 0, 255]))
        with self.assertRaises(ValueError):
            pixels.decode(bytes(32), 8, 8, 8)

    def test_png_crc_and_scanline(self):
        png = pixels.png_bytes(1, 1, bytes([1, 2, 3, 4]))
        offset = 8
        while offset < len(png):
            size = struct.unpack_from('>I', png, offset)[0]
            tag = png[offset + 4:offset + 8]
            payload = png[offset + 8:offset + 8 + size]
            crc = struct.unpack_from('>I', png, offset + 8 + size)[0]
            self.assertEqual(crc, zlib.crc32(tag + payload))
            if tag == b'IDAT':
                self.assertEqual(zlib.decompress(payload), bytes([0, 1, 2, 3, 4]))
            offset += size + 12


class AudioAndPathTests(unittest.TestCase):
    def test_dsp_signed_nibbles(self):
        source = bytearray(104)
        struct.pack_into('>III', source, 0, 14, 16, 22050)
        source[96:] = bytes([0, 0x1f, 0, 0, 0, 0, 0, 0])
        rate, pcm = pcm16(source)
        self.assertEqual(rate, 22050)
        self.assertEqual(struct.unpack_from('<2h', pcm), (1, -1))
        source[96] = 0x80
        with self.assertRaises(ValueError):
            pcm16(source)

    def test_output_traversal_and_overwrite(self):
        ignored = REPO / 'extracted'
        ignored.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ignored) as tmp:
            with patch('tools.assets.explorer.OUTPUT', Path(tmp)):
                # Redirecting the canonical output root itself is rejected.
                with self.assertRaises(ValueError):
                    safe_output(Path('a.png'))
        with self.assertRaises(ValueError):
            safe_output(Path('../../tools/assets/fixture.png'))
        output = REPO / 'extracted/assets-output'
        output.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=output) as tmp:
            existing = Path(tmp) / 'synthetic.txt'
            existing.write_text('synthetic', encoding='ascii')
            with self.assertRaises(ValueError):
                safe_output(existing.relative_to(output))
            self.assertEqual(existing.read_text(encoding='ascii'), 'synthetic')

    def test_source_traversal(self):
        with self.assertRaises(ValueError):
            file_path(REPO / 'tools/assets', '../../README.md')


def number(value):
    return [0x04000000, struct.unpack('>I', struct.pack('>f', value))[0], 0x1D]


def program():
    """label 0: skip; if flag 5 -> 11; wait 1; end; 11: &message -> text; goto 10; 17: text block."""
    return ([9, 0x1D,
             0, 0x20000005, 0x1D, (11 - 5) * 4]
            + [16] + number(1.0)
            + [12,
               0x0D, 144, (17 - 13) * 4, 0x7F7FFFFF,
               10, (10 - 16) * 4 & 0xFFFFFFFF,
               9, 0x1D, 0x41620000])


class ScriptTests(unittest.TestCase):
    def test_expression_forms(self):
        self.assertEqual(script.expression(number(2.0), 0), 3)
        self.assertEqual(script.expression([0x7F7FFFFF, 0x1D], 0), 1)
        self.assertEqual(script.literal([0x08000180, 0x1D], 0, 2), 1 + 0x80 / 255.0)
        words = [0x18] + number(1.0)
        with self.assertRaises(script.ScriptError):
            script.expression(words, 0)
        ignored = {0x18: 0}
        self.assertEqual(script.expression(words, 0, ignored=ignored), 4)
        self.assertEqual(ignored[0x18], 1)

    def test_control_flow_text_and_parallel_prefix(self):
        found, report = script.walk(program(), [0, 17 * 4])
        self.assertEqual(sorted(found), [0, 2, 6, 10, 11, 15, 17])
        self.assertEqual(found[2].targets, [11])
        self.assertEqual(found[15].targets, [10])
        self.assertTrue(found[11].parallel)
        self.assertEqual(found[17].text, (19, 20))
        self.assertEqual(report['pointers to text blocks'], 1)
        self.assertEqual(report['problems'], [])

    def test_sct_roundtrip_preserves_directory_code_and_tail(self):
        labels = (struct.pack('>I', 0) + b'init' + bytes(12) +
                  struct.pack('>I', 17 * 4) + b'message' + bytes(9))
        words = program() + [0xDEADBEEF]
        source = (struct.pack('>4HI', 2002, 6, 14, 0, 2) + labels +
                  struct.pack('>%dI' % len(words), *words) + b'\x7a')
        image = sct_roundtrip.SctFile.from_bytes(source)
        self.assertEqual(image.labels[0].name_slot, b'init' + bytes(12))
        self.assertEqual(image.tail, b'\x7a')
        self.assertEqual(image.to_bytes(), source)
        assembly = image.to_text()
        self.assertIn('ins 00000006 16 ', assembly)
        self.assertIn('raw ', assembly)
        self.assertEqual(sct_roundtrip.SctFile.from_text(assembly).to_bytes(), source)
        wait_line = next(line for line in assembly.splitlines() if line.startswith('ins 00000006 16 '))
        edited_text = assembly.replace(wait_line, wait_line.replace('3f800000', '40400000'))
        edited_image = sct_roundtrip.SctFile.from_text(edited_text)
        self.assertEqual(script.literal(edited_image.words, 7, 10), 3.0)
        changed_word, old = image.set_wait_frames(6, 3)
        self.assertEqual((changed_word, old), (8, struct.unpack('>I', struct.pack('>f', 1.0))[0]))
        edited = image.to_bytes()
        changed_at = 12 + len(labels) + 8 * 4
        self.assertEqual(edited[:changed_at], source[:changed_at])
        self.assertEqual(edited[changed_at + 4:], source[changed_at + 4:])
        self.assertEqual(script.walk(image.words, [x.offset for x in image.labels])[1]['problems'], [])

    def test_sct_text_rejects_missing_words_and_bad_annotation(self):
        image = sct_roundtrip.SctFile((2002, 6, 14, 0),
                                      [sct_roundtrip.Label(0, b'init' + bytes(12))],
                                      [9, 0x1D, 16] + number(1.0) + [12], b'')
        assembly = image.to_text()
        with self.assertRaisesRegex(ValueError, 'line'):
            sct_roundtrip.SctFile.from_text(assembly.replace('ins 00000002', 'ins 00000003'))
        with self.assertRaisesRegex(ValueError, 'annotation'):
            sct_roundtrip.SctFile.from_text(assembly.replace('ins 00000002 16', 'ins 00000002 17'))

    def test_sct_insert_and_remove_wait_relocate_references(self):
        image = sct_roundtrip.SctFile((2002, 6, 14, 0),
                                      [sct_roundtrip.Label(index * 4, bytes(16))
                                       for index in (0, 6, 17)], program(), b'')
        inserted = image.insert_wait_before(6, 3)
        self.assertEqual(len(inserted.words), len(image.words) + 4)
        self.assertEqual([item.offset for item in inserted.labels], [0, 6 * 4, 21 * 4])
        found, report = inserted.decoded()
        self.assertEqual(report['problems'], [])
        self.assertEqual(found[2].targets, [15])
        self.assertEqual(found[15].pointers, [21 * 4])
        self.assertEqual(found[19].targets, [14])
        self.assertEqual(script.literal(inserted.words, 7, 10), 3.0)
        self.assertEqual(sct_roundtrip.SctFile.from_text(inserted.to_text()).to_bytes(),
                         inserted.to_bytes())
        self.assertEqual(inserted.remove_wait(6).to_bytes(), image.to_bytes())

    def test_sct_insert_reencodes_long_little_endian_goto(self):
        far = 20000
        words = [10, script.swap((far - 1) * 4), 16] + number(1.0) + [12]
        words.extend([0] * (far - len(words)))
        words.append(12)
        image = sct_roundtrip.SctFile((2002, 6, 14, 0),
                                      [sct_roundtrip.Label(k * 4, bytes(16)) for k in (0, 2, far)],
                                      words, b'')
        inserted = image.insert_wait_before(2, 3)
        found, report = inserted.decoded()
        self.assertEqual(report['problems'], [])
        self.assertEqual(found[0].targets, [far + 4])
        self.assertIn('goto offset stored little-endian', found[0].notes)
        self.assertEqual(inserted.remove_wait(2).to_bytes(), image.to_bytes())

    def test_sct_edit_rejects_non_wait_and_computed_operand(self):
        image = sct_roundtrip.SctFile((2002, 6, 14, 0),
                                      [sct_roundtrip.Label(0, b'init' + bytes(12))],
                                      [9, 0x1D, 16, 0x20000001, 0x1D, 12], b'')
        with self.assertRaisesRegex(ValueError, 'single float literal'):
            image.set_wait_frames(2, 5)
        with self.assertRaisesRegex(ValueError, 'decoded wait'):
            image.set_wait_frames(0, 5)
        with self.assertRaisesRegex(ValueError, 'frames must'):
            image.set_wait_frames(2, 65536)

    def test_branch_into_an_instruction(self):
        # gosub into word 5, the '/' operator (12) of op 26's expression, which also decodes as END
        words = [11, (5 - 1) * 4, 12, 26, 0x20000001, 12, 0x1D, 12]
        _, report = script.walk(words, [0, 3 * 4])
        self.assertIn('instruction starts inside another', [p[1] for p in report['problems']])

    def test_long_goto_offset_stored_little_endian(self):
        words = [10, script.swap(0x10004)] + [12] * 0x4002
        ins = script.instruction(words, 0)
        self.assertEqual(ins.targets, [0x4002])
        self.assertEqual(ins.notes, ['goto offset stored little-endian'])

    def test_deferred_block_runs_one_instruction(self):
        block = [17] + number(1.0) + [script.swap(w) for w in [17] + number(2.0)]
        words = [129] + number(5.0) + [len(block) * 4] + block + [12]
        found, report = script.walk(words, [0])
        self.assertEqual(found[0].block, (5, 13))
        self.assertEqual(found[5].end, 9)
        self.assertEqual(report['deferred blocks with extra little-endian instructions'], 1)
        self.assertEqual(report['problems'], [])

    def test_lists_and_opcode_expression(self):
        words = [245, 2] + number(1.0) + number(2.0) + [162] + number(0.0)[1:] + [12]
        found, report = script.walk([w for w in words], [0])
        self.assertEqual(found[0].end, 8)
        self.assertEqual(found[8].end, 11)
        self.assertEqual(report['problems'], [])

    def test_disassembly_hides_text(self):
        text = '\n'.join(script.disassemble(program(), [(0, 0), (1, 17 * 4)]))
        self.assertIn('<text 4 bytes>', text)
        self.assertNotIn('Ab', text)
        self.assertIn('PRINT_MES @68', text)


if __name__ == '__main__':
    unittest.main()
