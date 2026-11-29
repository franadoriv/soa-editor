"""Tests for the restricted Lua-syntax SCT listing."""

import unittest

from . import sct_lua
from .sct_roundtrip import Label, SctFile


def sample():
    return SctFile((2002, 6, 14, 0), [Label(0, b"init" + bytes(12))],
                   [9, 0x1D, 16, 0x04000000, 0x3F800000, 0x1D, 12, 0xDEADBEEF], b"\x7a")


class ListingTests(unittest.TestCase):
    def test_exact_round_trip_and_wait_edit(self):
        image = sample()
        listing = sct_lua.to_lua(image)
        self.assertIn("sct.wait(0x00000002, 1)", listing)
        self.assertIn("sct.raw(0x00000007", listing)
        self.assertEqual(sct_lua.from_lua(listing).to_bytes(), image.to_bytes())
        edited = sct_lua.from_lua(listing.replace("sct.wait(0x00000002, 1)",
                                                  "sct.wait(0x00000002, 3)"))
        self.assertEqual(edited.words[4], 0x40400000)
        self.assertEqual(edited.words[:4], image.words[:4])
        self.assertEqual(edited.words[5:], image.words[5:])

    def test_rejects_arbitrary_lua_and_wrong_addresses(self):
        listing = sct_lua.to_lua(sample())
        with self.assertRaisesRegex(ValueError, "unsupported SCTLIST syntax"):
            sct_lua.from_lua(listing + 'os.execute("anything")\n')
        with self.assertRaisesRegex(ValueError, "invalid SCTASM line"):
            sct_lua.from_lua(listing.replace("sct.wait(0x00000002", "sct.wait(0x00000003"))


if __name__ == "__main__":
    unittest.main()
