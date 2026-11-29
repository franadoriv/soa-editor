#!/usr/bin/env python3
"""Discs made with the editor (--project-disc), with the intro changed in Lua and a new scene, run by Dolphin.

    python tools/soa-editor/tests/dolphin_intro.py --image DISC.iso

DISC.iso is an uncompressed image of the user's disc (tools/make.py's `build mod-disc` makes one from the
.rvz). The test makes the same two changes to me201a as tools/port/tests/lua_intro.py:
  1. the first message of a new game (label Mopt00001) gets a line of the test's own;
  2. the opening (label me201aa02) waits 60 more script ticks.
It builds a disc image with the project (soa-editor --project-disc) and checks that:
  1. the image is the original but for the file table's entry of me201a.sct and the new script, written
     after the disc's last file;
  2. in Dolphin, with the same input, the new game is the same, frame for frame, until the message box;
  3. the frames that differ next differ only in the message box, which shows the new line;
  4. after them, the frames are the same again until the opening, which fades in 60 frames later: the
     game draws one frame per script tick, at 30 a second.
A second disc carries the new scene of lua_intro.py: me201z, on the map of me201a, which me201a goes to at
once. Its file table gains me201z.sct and a201z.mld, an entry for the data of a201a.mld; every file of the
disc but me201a.sct stays where it was. In Dolphin it shows its message over a dark screen.
The captures run with no emulation of the disc drive's speed (--fast-disc), so that the new script's place
on the disc does not change the timing. Captures, projects and images stay under the ignored build/mod-disc/,
because they hold the game's pictures and text; the images and captures are removed when every check passes. Windows only (Dolphin's window opens; the desktop must not be
locked); about three minutes.
"""

import argparse
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "port" / "tests"))
from lua_intro import BOX_TOP, MAP_OF, NEW_SCENE, WAIT, edit, editor, new_scene_project  # noqa: E402

PAD = "952-957:START,1224-1229:START,1524-1529:START,2124-3000/40:A"
FRAMES = 1500  # the opening fades in near frame 1430 with the edited script
OUT = ROOT / "build" / "mod-disc" / "test"


def fail(message):
    print("FAIL: " + message)
    sys.exit(1)


def table(path):
    """The file table: {lower-case path: (entry offset in the image, file offset, size)}."""
    with open(path, "rb") as f:
        head = f.read(0x440)
        offset, size = struct.unpack(">II", head[0x424:0x42C])
        f.seek(offset)
        fst = f.read(size)
    count = struct.unpack(">I", fst[8:12])[0]
    strings = fst[count * 12:]
    files, open_dirs = {}, [(count, "")]
    for index in range(1, count):
        while len(open_dirs) > 1 and index >= open_dirs[-1][0]:
            open_dirs.pop()
        word, start, length = struct.unpack(">III", fst[index * 12:index * 12 + 12])
        name = strings[word & 0xFFFFFF:strings.index(b"\0", word & 0xFFFFFF)].decode("shift_jis")
        path = (open_dirs[-1][1] + "/" + name).lstrip("/")
        if word >> 24:
            open_dirs.append((length, path))
        else:
            files[path.lower()] = (offset + index * 12, start, length)
    return files


def differences(a, b):
    """The byte ranges where two files of the same size differ, merged when less than 64 bytes apart."""
    ranges, position, chunk = [], 0, 1 << 22
    with open(a, "rb") as x, open(b, "rb") as y:
        while True:
            p, q = x.read(chunk), y.read(chunk)
            if not p and not q:
                return ranges
            if len(p) != len(q):
                fail("the image's size changed")
            if p != q:
                for i in range(len(p)):
                    if p[i] != q[i]:
                        at = position + i
                        if ranges and at - ranges[-1][1] < 64:
                            ranges[-1][1] = at + 1
                        else:
                            ranges.append([at, at + 1])
            position += len(p)


def capture(name, image, card):
    folder = OUT / "dolphin" / name
    run = subprocess.run([sys.executable, "tools/port/tests/reference/capture.py", name, "--dir", str(folder),
                          "--image", str(image), "--pad", PAD, "--card", str(card), "--fast-disc",
                          "--frames", str(FRAMES), "--seconds", "300"], cwd=ROOT, capture_output=True, text=True)
    frames = folder / "Dump" / "Frames"
    if run.returncode or not (frames / ("framedump_%d.png" % FRAMES)).is_file():
        print(run.stdout[-2000:] + run.stderr[-2000:])
        fail("Dolphin did not dump %d frames of the %s disc" % (FRAMES, name))
    return frames


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--image", required=True, help="uncompressed image of the user's disc")
    args = parser.parse_args()
    from PIL import Image, ImageChops
    base = Path(args.image).resolve()
    disc = Path(os.environ.get("SOAL_DISC", ROOT / "build/disc-extract/files"))
    card = ROOT / "build" / "port-win" / "tests" / "empty.raw"
    if not card.is_file():
        subprocess.run([sys.executable, "tools/port/card.py", "create", str(card)], cwd=ROOT, check=True,
                       stdout=subprocess.DEVNULL)

    shutil.rmtree(OUT, ignore_errors=True)
    project = OUT / "project"
    source = project / "scripts" / "field" / "me201a.lua"
    source.parent.mkdir(parents=True)
    lua = editor("--root", str(disc), "--lua", "me201a.sct")
    source.write_bytes(edit(lua).encode("utf-8"))
    image = OUT / "GEAE8P.iso"
    print(editor("--project-disc", str(project), "--image", str(base), "--disc-out", str(image)).strip())
    scene_project = OUT / "new-scene"
    new_scene_project(scene_project, lua)
    scene_image = OUT / "new-scene.iso"
    print(editor("--project-disc", str(scene_project), "--image", str(base), "--disc-out", str(scene_image)).strip())

    sct = (project / "build" / "field" / "me201a.sct").read_bytes()
    old, new = table(base)["field/me201a.sct"], table(image)["field/me201a.sct"]
    expected = [[old[0] + 4, old[0] + 12], [new[1], new[1] + len(sct)]]
    found = differences(base, image)
    with open(image, "rb") as f:
        f.seek(new[1])
        placed = f.read(new[2])
    end = max(start + length for _, start, length in table(base).values())
    if found != expected or placed != sct or new[1] < end:
        fail("the image differs from the original in %s, not only in me201a's entry and its new copy" % found)
    print("ok: the image is the original but for me201a's entry and the new script after the last file")
    before, after = table(base), table(scene_image)
    new_map, old_map = "field/a%s.mld" % NEW_SCENE[2:], "field/a%s.mld" % MAP_OF[2:]
    with open(scene_image, "rb") as f:
        f.seek(after["field/%s.sct" % NEW_SCENE][1])
        added = f.read(after["field/%s.sct" % NEW_SCENE][2])
    moved = [p for p, entry in before.items() if after.get(p, (0, 0, 0))[1:] != entry[1:]]
    if (set(after) - set(before) != {"field/%s.sct" % NEW_SCENE, new_map} or moved != ["field/me201a.sct"]
            or after[new_map][1:] != before[old_map][1:]
            or added != (scene_project / "build" / "field" / (NEW_SCENE + ".sct")).read_bytes()):
        fail("the new scene's image does not have exactly the new scene, its map's alias and a changed me201a")
    print("ok: the new scene's image adds %s.sct and %s, the data of %s; only me201a moved"
          % (NEW_SCENE, new_map, old_map))

    original, edited = capture("original", base, card), capture("edited", image, card)
    scene = capture("new-scene", scene_image, card)
    print("ok: Dolphin ran %d frames of a new game from each disc" % FRAMES)

    def load(folder, n):
        return Image.open(folder / ("framedump_%d.png" % n)).convert("RGB")

    def changed(n):
        """Pixels whose largest channel differs by more than 3: above the message box, inside it."""
        mask = ImageChops.difference(load(original, n), load(edited, n)).convert("L").point(lambda v: v > 3 and 255)
        width, height = mask.size
        return mask.crop((0, 0, width, BOX_TOP)).histogram()[255], mask.crop((0, BOX_TOP, width, height)).histogram()[255]

    n = 1
    while n <= FRAMES and changed(n) == (0, 0):
        n += 1
    message = n
    largest = 0
    while n <= FRAMES and changed(n) != (0, 0):
        above, inside = changed(n)
        if above:
            fail("frame %d differs above the message box (%d pixels)" % (n, above))
        largest = max(largest, inside)
        n += 1
    if n - message < 5 or largest < 500:
        fail("no message box with the new line: frames %d to %d differ in at most %d pixels" % (message, n - 1, largest))
    print("ok: frames 1 to %d are the same; %d to %d differ only in the message box (up to %d pixels)"
          % (message - 1, message, n - 1, largest))
    after = n
    while n <= FRAMES and changed(n) == (0, 0):
        n += 1
    opening = n

    def lit(folder, k):
        """Some channel of some pixel above 3: the same measure as changed()."""
        return max(high for _, high in load(folder, k).getextrema()) > 3

    def fade_in(folder):
        """The first lit frame after the black before the opening."""
        k = after
        while k <= FRAMES and lit(folder, k):
            k += 1
        while k <= FRAMES and not lit(folder, k):
            k += 1
        return k
    lit_original, lit_edited = fade_in(original), fade_in(edited)
    print("the frames are the same again until %d; the opening fades in at frame %d with the disc's script, "
          "%d with the project's" % (opening - 1, lit_original, lit_edited))
    if lit_original != opening or lit_edited - lit_original != WAIT:
        fail("the opening did not start %d frames later" % WAIT)
    print("ok: wait(%d) delayed the opening by %d frames" % (WAIT, WAIT))

    def message_over_dark(folder, k):
        """Text in the message box (pixels brighter than 128) and nothing lit above it."""
        frame = load(folder, k).convert("L")
        above = frame.crop((0, 0, frame.width, BOX_TOP)).getextrema()[1]
        text = sum(frame.crop((0, BOX_TOP, frame.width, frame.height)).histogram()[129:])
        return above <= 3 and text >= 500
    shown = [k for k in range(1, FRAMES + 1, 5) if message_over_dark(scene, k)]
    if not shown or any(message_over_dark(original, k) for k in shown):
        fail("the new scene's message was not shown over a dark screen (or the original disc shows the same)")
    print("ok: the new scene showed its message, frames %d to %d" % (shown[0], shown[-1]))
    for big in (image, scene_image, OUT / "dolphin"):
        shutil.rmtree(big, ignore_errors=True) if big.is_dir() else big.unlink()
    print("removed the images and the captures (about 5 GB); a failure leaves them in %s" % OUT.relative_to(ROOT))


if __name__ == "__main__":
    main()
