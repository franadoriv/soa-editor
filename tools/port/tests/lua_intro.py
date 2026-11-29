#!/usr/bin/env python3
"""The scene a new game starts with, changed in its Lua source, and a new scene, run by the PC port.

    python tools/port/tests/lua_intro.py

This is the editor's workflow for a mod, without its window. The editor (tools/soa-editor) decompiles the
user's me201a.sct into Lua, and the test changes that text as a person would in the editor's Lua tab. It
builds each project with the editor (--project-build). The first project changes two things:
  1. the scene's first message (label Mopt00001, shown a few seconds into a new game) gets a line of
     this test's own;
  2. the opening (label me201aa02) waits 60 more script ticks before anything else.
The second project adds a scene, me201z, written here: it shows a message of its own on the map of me201a
(scenes.txt), and me201a goes to it as soon as its loop runs.
Then it plays the start of a new game three times, side by side: with the disc's script and with each
project's (SOAL_SCT_DIR). It checks that:
  1. the edited run read me201a.sct from the project, and the disc's run read it from the disc;
  2. the frame before the first message is the same in both;
  3. the frame that shows the message differs in the message box and nowhere else;
  4. the opening's first model is read 120 retraces later: 60 script ticks of two retraces each;
  5. the third run read me201z.sct from its project and its map a201z.mld as a201a.mld (aliases.txt), and
     showed a message box over a dark screen, where the disc's run shows the rumble question over a picture.
The projects, frames and logs stay under the ignored build/ folder, because they hold the game's text. It
needs the user's extracted disc (SOAL_DISC, default build/disc-extract/files), the port and cargo; without
cargo the test says it was skipped. It takes well under a minute once the editor is built.
"""

import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from sprite_check import read_png  # noqa: E402

MENU = "952-957:START,1224-1229:START,1524-1529:START"
PAD = MENU + ",2124-3000/40:A"  # A through the first messages, as tools/port/tests/newgame.sh does
FRAMES = 3000
# Retraces; SOAL_DUMP_EVERY=20 dumps the frames of the retraces that are multiples of 40.
BEFORE, MESSAGE = 2280, 2360  # no message box yet; the first message fully shown
BOX_TOP = 340  # rows from here down hold the message box
MARK = "This line was written in Lua."
WAIT = 60
OPENING_MODEL = "field/a201aa02c.mld"
NEW_SCENE, MAP_OF = "me201z", "me201a"
# The new scene: a message of its own, shown once, on a map it does not draw anything of.
NEW_SCENE_LUA = """-- %s.sct: a new scene, on the map of %s (scenes.txt)
version(2002, 6, 14, 0)
::init::
skip(1)
player_place(0, 0, 0, 0, 0)
stop()
::loop::
skip(1)
if byte[0x70] == 0 then
  byte[0x70] = 1
  screen_fade_in(30)
  PRINT_MES(Mnew00001, default2)
end
stop()
::mesnew::
skip(1)
::Mnew00001::
text(1, [[\\h(\u3000)This scene is new: it was written in Lua.\\e]])
stop()
""" % (NEW_SCENE, MAP_OF)


def fail(message):
    print("FAIL: " + message)
    sys.exit(1)


def editor(*arguments):
    run = subprocess.run(["cargo", "run", "--quiet", "--release", "--manifest-path",
                          "tools/soa-editor/Cargo.toml", "--", *arguments],
                         cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
    if run.returncode:
        print(run.stdout + run.stderr)
        fail("the editor failed: " + " ".join(arguments))
    return run.stdout


def edit(lua):
    """The two changes, made on the decompiled text."""
    text = re.compile(r"^::Mopt00001::\ntext\((\d+), \[(=*)\[(\\h\([^)]*\))?(.*?)(\\e)?\]\2\]\)", re.M | re.S)
    found = text.search(lua)
    if not found:
        fail("the decompiled me201a has no message Mopt00001 in the expected form")
    lua = lua[:found.start(4)] + MARK + lua[found.end(4):]
    opening = re.compile(r"^::me201aa02::\nskip\(1\)\n", re.M)
    found = opening.search(lua)
    if not found:
        fail("the decompiled me201a has no label me201aa02 followed by skip(1)")
    return lua[:found.end()] + "wait(%d)\n" % WAIT + lua[found.end():]


def jump(lua):
    """me201a goes to the new scene as soon as its loop runs."""
    loop = re.compile(r"^::loop::\nskip\(1\)\n", re.M)
    found = loop.search(lua)
    if not found:
        fail("the decompiled me201a has no label loop followed by skip(1)")
    return lua[:found.end()] + 'map_change("%s.sct")\nstop()\n' % NEW_SCENE + lua[found.end():]


def new_scene_project(project, lua):
    """A project with the new scene, its map (scenes.txt) and me201a going to it."""
    field = project / "scripts" / "field"
    field.mkdir(parents=True)
    (field / "me201a.lua").write_bytes(jump(lua).encode("utf-8"))
    (field / (NEW_SCENE + ".lua")).write_bytes(NEW_SCENE_LUA.encode("utf-8"))
    (project / "scenes.txt").write_text("%s %s\n" % (NEW_SCENE, MAP_OF), encoding="utf-8")


def message_over_dark(path):
    """Text in the message box (pixels brighter than 128) and nothing lit above it."""
    width, height, rows = read_png(path)
    above = max(max(row) for row in rows[:BOX_TOP])
    text = sum(sum(1 for x in range(0, width * 3, 3) if max(row[x:x + 3]) > 128) for row in rows[BOX_TOP:])
    return above <= 3 and text >= 500


def start(binary, card, out, disc, sct_dir=None):
    (out / "frames").mkdir(parents=True)
    shutil.copyfile(card, out / "card.raw")
    env = os.environ.copy()
    for key in ("SOAL_SCT_DIR", "SOAL_LUA_DIR", "SOAL_LUA_CHUNK", "SOAL_POKE", "SOAL_VIDEO", "SOAL_WAV",
                "SOAL_DUMP_EVERY", "SOAL_DUMP_FROM", "SOAL_SCENE_SELECT"):
        env.pop(key, None)
    env.update(SOAL_DISC=str(disc), SOAL_CARD=str(out / "card.raw"), SOAL_FRAMES=str(FRAMES),
               SOAL_WINDOW="0", SOAL_PAD=PAD, SOAL_TRACE="dvd", SOAL_DUMP=str(out / "frames"),
               SOAL_DUMP_FROM=str(BEFORE), SOAL_DUMP_EVERY="20")
    if sct_dir:
        env["SOAL_SCT_DIR"] = str(sct_dir)
    log = open(out / "run.log", "w", encoding="utf-8")
    return subprocess.Popen([str(binary)], cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT), log


def opened(log, name):
    found = re.search(r"DVD: frame (\d+): %s " % re.escape(name), log)
    return int(found[1]) if found else None


def rows_differ(a, b):
    """Pixels whose largest channel differs by more than 3, above and inside the message box."""
    width, height, first = read_png(a)
    _, _, second = read_png(b)
    above = inside = 0
    for y, (p, q) in enumerate(zip(first, second)):
        count = sum(max(abs(p[x + k] - q[x + k]) for k in range(3)) > 3 for x in range(0, width * 3, 3))
        if y < BOX_TOP:
            above += count
        else:
            inside += count
    return above, inside


def main():
    if shutil.which("cargo") is None:
        print("skipped: the editor is built with cargo, which is not installed here")
        return
    windows = os.name == "nt"
    platform = "port-win" if windows else "port"
    binary = ROOT / "build" / platform / ("soal.exe" if windows else "soal")
    disc = Path(os.environ.get("SOAL_DISC", ROOT / "build/disc-extract/files"))
    out = ROOT / "build" / platform / "tests" / "lua-intro"
    card = out.parent / "empty.raw"  # the empty card of newgame.sh
    if not card.is_file():
        subprocess.run([sys.executable, "tools/port/card.py", "create", str(card)], cwd=ROOT, check=True,
                       stdout=subprocess.DEVNULL)
    shutil.rmtree(out, ignore_errors=True)
    project = out / "project"
    source = project / "scripts" / "field" / "me201a.lua"
    source.parent.mkdir(parents=True)

    lua = editor("--root", str(disc), "--lua", "me201a.sct")
    source.write_bytes(edit(lua).encode("utf-8"))
    print(editor("--project-build", str(project)).strip().splitlines()[-1])
    if not (project / "build" / "field" / "me201a.sct").is_file():
        fail("the project build wrote no me201a.sct")
    scene_project = out / "new-scene"
    new_scene_project(scene_project, lua)
    print(editor("--project-build", str(scene_project)).strip().splitlines()[-1])

    runs = {"disc": start(binary, card, out / "runs" / "disc", disc),
            "project": start(binary, card, out / "runs" / "project", disc, project / "build"),
            "new-scene": start(binary, card, out / "runs" / "new-scene", disc, scene_project / "build")}
    logs = {}
    for name, (process, log) in runs.items():
        code = process.wait(timeout=600)
        log.close()
        logs[name] = (out / "runs" / name / "run.log").read_text(encoding="utf-8", errors="replace")
        if code or "stopping after %d frames" % FRAMES not in logs[name]:
            fail("the run with the %s's script ended with an error; see its run.log" % name)
    print("ok: the three runs played %d retraces of a new game" % FRAMES)

    override = "DVD: SCT override: field/me201a.sct"
    if override not in logs["project"] or override in logs["disc"]:
        fail("the edited run did not read me201a.sct from the project (or the other run did)")
    print("ok: the edited run read me201a.sct from the project")

    frame = "frames/frame-%06d.png"
    disc_run, edited_run = out / "runs" / "disc", out / "runs" / "project"
    above, inside = rows_differ(disc_run / (frame % BEFORE), edited_run / (frame % BEFORE))
    if above or inside:
        fail("retrace %d, before the first message, differs between the runs (%d pixels)" % (BEFORE, above + inside))
    print("ok: retrace %d, before the first message, is the same in both runs" % BEFORE)
    above, inside = rows_differ(disc_run / (frame % MESSAGE), edited_run / (frame % MESSAGE))
    print("retrace %d: %d pixels differ in the message box, %d above it" % (MESSAGE, inside, above))
    if above or inside < 500:
        fail("the first message is not the only thing that changed on screen")
    print("ok: the first message shows the edited line")

    first, edited = opened(logs["disc"], OPENING_MODEL), opened(logs["project"], OPENING_MODEL)
    if first is None or edited is None:
        fail("a run did not reach the opening (%s)" % OPENING_MODEL)
    print("the opening's first model was read at retrace %d with the disc's script, %d with the project's"
          % (first, edited))
    if edited - first != 2 * WAIT:
        fail("the opening started %d retraces later, not %d" % (edited - first, 2 * WAIT))
    print("ok: wait(%d) delayed the opening by %d retraces" % (WAIT, 2 * WAIT))

    log = logs["new-scene"]
    if "DVD: SCT override: field/%s.sct" % NEW_SCENE not in log:
        fail("the third run did not read %s.sct from its project" % NEW_SCENE)
    if "DVD: alias: field/a201z.mld is field/a201a.mld" not in log or opened(log, "field/a201z.mld") is None:
        fail("the third run did not read the new scene's map through its alias")
    print("ok: the third run read %s.sct at retrace %d and its map as a201a.mld"
          % (NEW_SCENE, opened(log, "field/%s.sct" % NEW_SCENE)))
    shown = [n for n in range(BEFORE, FRAMES, 40)
             if message_over_dark(out / "runs" / "new-scene" / (frame % n))]
    if not shown or any(message_over_dark(disc_run / (frame % n)) for n in shown):
        fail("the new scene's message was not shown over a dark screen (or the disc's run shows the same)")
    print("ok: the new scene showed its message at retraces %d to %d" % (shown[0], shown[-1]))


if __name__ == "__main__":
    main()
