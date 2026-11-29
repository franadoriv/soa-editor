"""Check the supported Lua-to-SCT boundary with synthetic scripts."""

import unittest

from .lua_to_sct import compile_source
from .sct_roundtrip import Label, SctFile


def template():
    return SctFile((2002, 6, 14, 0),
                   [Label(0, b"init" + bytes(12)), Label(4, b"loop" + bytes(12))],
                   [12, 12], b"")


class LuaCompilerTests(unittest.TestCase):
    def test_flag_wait_sequence_decodes_and_keeps_frame_operands(self):
        image = compile_source("scene.flag(2000, true)\nscene.wait(2)\n"
                               "scene.flag(2000, false)\n", template())
        self.assertEqual(image.words[:2], [12, 12])
        self.assertEqual([image.words[index] for index in (2, 6, 10, 14)], [17, 16, 18, 10])
        self.assertEqual(image.words[8], 0x40000000)
        self.assertEqual(image.labels[1].offset, 8)
        found, _ = image.decoded()
        self.assertEqual(found[14].targets, [1])
        self.assertEqual(type(image).from_bytes(image.to_bytes()).to_bytes(), image.to_bytes())

    def test_rejects_untranslatable_lua_and_out_of_range_values(self):
        for source, expected in (("if true then scene.wait(1) end", "unsupported"),
                                 ("scene.wait(65536)", "wait exceeds"),
                                 ("scene.flag(27328, true)", "flag index")):
            with self.subTest(source=source), self.assertRaisesRegex(ValueError, expected):
                compile_source(source, template())
        with self.assertRaisesRegex(ValueError, "exactly one loop label"):
            compile_source("scene.wait(1)", SctFile((2002, 6, 14, 0),
                                                   [Label(0, b"init" + bytes(12))], [12], b""))


if __name__ == "__main__":
    unittest.main()
