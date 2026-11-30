#!/usr/bin/env python3
"""A web export of the PC port for some scenes of a mod project: a folder with index.html to serve over HTTP.

    python3 tools/port/web_export.py --project mods/black-moon --scenes me034z --new-game me034z \\
        --out build/web-export/black-moon

The folder holds the web host (port/web/), the game module the macOS build links (build/port-macos/guest.wasm),
the project's compiled files, a new memory card, and only the files of the disc that the chosen scenes and the
title read. Those are found by running the port without a window with its file trace on (SOAL_TRACE=dvd):
once through the title to New Game, and once for each scene, started directly and with A pressed all along,
until the game leaves it for another scene. What a scene's script names to the commands that load files is
added. The folder holds the game's code and data, so it is for the owner of the disc, like the port itself.

    --scenes     the scenes in the export, separated by commas (me034z,me034a)
    --start      where the export starts: "title" (the default), or one of the scenes, without logos or title
    --new-game   the scene the title's New Game starts in (SOAL_NEW_GAME_SCENE); the game's own is me201a
    --attract    keep the demos the title plays before it shows (their files are large); left out otherwise
    --saves      keep the title's menu (New Game, Continue); without it START at the title begins a new game
                 (SOAL_SAVES=0), which suits an export: the browser does not keep the memory card
    --out        the export's folder. A folder that is there is replaced when it is empty or an earlier
                 export (it has manifest.json and guest.wasm); any other folder is refused

The editor's Export window runs this (tools/soa-editor/src/export.rs). port/web/README.md has the rest.
"""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
SCENE_NAME = re.compile(r"me\d{3}[a-z]")
FILE_READ = re.compile(r"DVD: frame \d+: (\S+) \(\d+ bytes\)")
SCRIPT_READ = re.compile(r"field/(me\d{3}[a-z])\.sct$", re.IGNORECASE)
ALIAS = re.compile(r"DVD: alias: (\S+) is (\S+)")
NOT_FOUND = re.compile(r"DVD: no such file: (\S+)")
OWN_NEW_GAME = "me201a"  # titleNewGameScriptPath
ATTRACT = {"me299a", "me297a"}  # the demos of the title (titleStartOpeningScript, titleStartMe297aScript)
TITLE_FRAMES = 8000  # New Game is reached before retrace 1000 without the demos, 2000 with them
ATTRACT_FRAMES = 40000  # both demos and the wait at the title between them


def fail(message):
    sys.exit("web export: " + message)


def say(message):
    print(message, flush=True)


def actual(directory, relative):
    """The file `relative` under `directory` whatever the case of its name, as the disc's reader finds it."""
    path = directory
    for part in Path(relative).parts:
        if not path.is_dir():
            return None
        found = [p for p in path.iterdir() if p.name.lower() == part.lower()]
        if not found:
            return None
        path = found[0]
    return path if path.is_file() else None


class Tracer:
    """Runs of the port without a window that list the disc files read."""

    def __init__(self, port, disc, project_build, work, card):
        self.port, self.disc, self.project_build, self.work, self.card = port, disc, project_build, work, card
        work.mkdir(parents=True, exist_ok=True)
        # The macOS port's game code reads files only under its working folder (port/macos/main.c gives it
        # "." and no more): the folder that holds the disc, the project and the work files, which is the
        # repository unless the project or the disc is somewhere else.
        self.base = Path(os.path.commonpath([disc.parent, project_build, work]))

    def run(self, name, frames, settings, ends):
        """The files read in `frames` retraces with `settings`, up to the read of a scene's script for which
        `ends(scene)` is true: the game goes to that scene then, and the run is stopped. Returns the names,
        the scenes whose scripts were read, and the scene that ended the run (None: it reached its frames)."""
        shutil.copyfile(self.card, self.work / "card.raw")  # each run from the same new card
        env = {key: value for key, value in os.environ.items() if not key.startswith("SOAL_")}
        relative = lambda p: os.path.relpath(p, self.base)
        env.update(SOAL_DISC=relative(self.disc), SOAL_DOL=relative(self.disc.parent / "sys" / "main.dol"),
                   SOAL_CARD=relative(self.work / "card.raw"), SOAL_SCT_DIR=relative(self.project_build),
                   SOAL_FRAMES=str(frames), SOAL_WINDOW="0", SOAL_MUTE="1", SOAL_GFX="soft", SOAL_TRACE="dvd")
        env.update(settings)
        names, aliases, entered, ended = set(), {}, set(), None
        asked = {}  # how many times in a row the game asked for a file that is not there
        log = self.work / f"{name}.log"
        with open(log, "w", encoding="utf-8") as out:
            process = subprocess.Popen([str(self.port)], cwd=self.base, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                       encoding="utf-8", errors="replace")
            for line in process.stdout:
                out.write(line)
                if "FATAL" in line:
                    process.kill()
                    fail(f"the port stopped with an error in the run \"{name}\": see {log}")
                alias = ALIAS.search(line)
                if alias:
                    # a new scene's map is read under its own name from another scene's file (aliases.txt)
                    aliases[alias.group(1)] = alias.group(2)
                absent = NOT_FOUND.search(line)
                if absent:
                    # the game asks again and again for a file it must have, and its clock stands still
                    asked[absent.group(1)] = asked.get(absent.group(1), 0) + 1
                    if asked[absent.group(1)] >= 50:
                        process.kill()
                        fail(f"in the run \"{name}\" the game waits for {absent.group(1)}, which is not on the disc or in the project's build: see {log}")
                read = FILE_READ.search(line)
                if not read:
                    continue
                script = SCRIPT_READ.search(read.group(1))
                if script and ends(script.group(1).lower()):
                    ended = script.group(1).lower()
                    process.kill()
                    break
                if script:
                    entered.add(script.group(1).lower())
                names.add(read.group(1))
            process.wait()
        return {aliases.get(name, name) for name in names}, entered, ended


def named_in_script(project, scene):
    """Disc files the scene's script names: model files, sound banks."""
    names = set()
    source = project / "scripts" / "field" / f"{scene}.lua"
    if source.is_file():
        text = source.read_text(encoding="utf-8")
        for name in re.findall(r'model_(?:load_wait|wait_loaded)\("([^"]+)"\)', text):
            names.add("field/" + name)
        for bank in re.findall(r'sound_bank_(?:load_wait|load|wait)\("([^"]+)"\)', text):
            names.update({f"sound/{bank}.info", f"sound/{bank}.samp"})
    return names


def clear(out):
    """An empty folder at `out`. What is there is removed only when it is an earlier export."""
    if out.exists():
        if not out.is_dir():
            fail(f"{out} is a file, not a folder")
        held = [p.name for p in out.iterdir() if p.name != ".DS_Store"]
        if held and not ((out / "manifest.json").is_file() and (out / "guest.wasm").is_file()):
            fail(f"{out} holds other files and is not an earlier export: it is not replaced. Choose another folder name")
        shutil.rmtree(out)
    out.mkdir(parents=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--project", required=True, type=Path, help="the mod project (its build/ folder is exported)")
    parser.add_argument("--scenes", required=True, help="the scenes in the export, separated by commas (me034z,me034a)")
    parser.add_argument("--start", default="title", help="\"title\" or the scene the export starts in")
    parser.add_argument("--new-game", default=OWN_NEW_GAME, help="the scene the title's New Game starts in")
    parser.add_argument("--attract", action="store_true", help="keep the demos the title plays before it shows")
    parser.add_argument("--saves", action="store_true", help="keep the title's menu with Continue; otherwise START begins a new game")
    parser.add_argument("--out", required=True, type=Path, help="the export's folder; an earlier export there is replaced")
    parser.add_argument("--disc", type=Path, default=ROOT / "build/disc-extract/files", help="the extracted disc's files folder")
    parser.add_argument("--frames", type=int, default=13000, help="retraces to follow each scene for, at most")
    arguments = parser.parse_args()
    project, out, disc = (path.resolve() for path in (arguments.project, arguments.out, arguments.disc))
    scenes = [name.strip().lower() for name in arguments.scenes.split(",") if name.strip()]
    start, new_game = arguments.start.lower(), arguments.new_game.lower()
    module = ROOT / "build/port-macos/guest.wasm"
    port = ROOT / "build/port-macos/soal"
    for needed in (module, port, disc / "field", project / "build"):
        if not needed.exists():
            fail(f"{needed} is missing")
    if not scenes:
        fail("no scene was chosen")
    for scene in scenes:
        if not SCENE_NAME.fullmatch(scene):
            fail(f"{scene} is not a scene name (me, three digits, a letter)")
        if actual(project / "build", f"field/{scene}.sct") is None and actual(disc, f"field/{scene}.sct") is None:
            fail(f"scene {scene} has no script in the project's build or on the disc")
    if start != "title" and start not in scenes:
        fail(f"the start, {start}, is not one of the scenes of the export")
    if new_game not in scenes:
        fail(f"New Game's scene, {new_game}, is not one of the scenes of the export")

    began = time.time()
    work = ROOT / "build/web-export/.trace"
    work.mkdir(parents=True, exist_ok=True)
    card = work / "new-card.raw"
    subprocess.run([sys.executable, "tools/port/card.py", "create", str(card)], cwd=ROOT, check=True, stdout=subprocess.DEVNULL)
    tracer = Tracer(port, disc, project / "build", work, card)
    steps = 1 + len(scenes) + (1 if arguments.attract else 0) + 1
    step = 0

    def announce(what):
        nonlocal step
        step += 1
        say(f"[{step}/{steps}] {what}")

    # the title, up to New Game: START to pass the title and choose New Game, A for the card's question
    announce("following the title to New Game")
    title = {"SOAL_PAD": f"600-{TITLE_FRAMES}/150:START,640-{TITLE_FRAMES}/40:A", "SOAL_NEW_GAME_SCENE": new_game}
    if not arguments.attract:
        title["SOAL_ATTRACT"] = "0"
    if not arguments.saves:
        title["SOAL_SAVES"] = "0"
    names, _, reached = tracer.run("title", TITLE_FRAMES, title, lambda scene: scene not in ATTRACT)
    if reached != new_game:
        fail(f"the title did not reach New Game in {TITLE_FRAMES} retraces: see {work / 'title.log'}")
    if arguments.attract:
        announce("following the title's demos")
        names |= tracer.run("attract", ATTRACT_FRAMES, {}, lambda scene: scene not in ATTRACT)[0]
    leads = {}
    for scene in scenes:
        announce(f"following scene {scene}")
        settings = {"SOAL_SCENE": scene, "SOAL_PAD": f"900-{arguments.frames}/40:A", "SOAL_NEW_GAME_SCENE": new_game}
        if not arguments.attract:
            settings["SOAL_ATTRACT"] = "0"
        read, entered, after = tracer.run(scene, arguments.frames, settings, lambda other, scene=scene: other != scene)
        if scene not in entered:
            fail(f"the port did not enter scene {scene}: see {work / (scene + '.log')}")
        names |= read | named_in_script(project, scene)
        if after:
            leads[scene] = after

    announce("copying the files")
    clear(out)
    files = {}

    def put(source, target):
        (out / target).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, out / target)
        files[target] = source.stat().st_size

    missing = []
    for name in sorted(names):
        source = actual(disc, name)
        if source is None:
            # a file of the project (a scene's script, its map under another name) is not on the disc
            if actual(project / "build", name) is None:
                missing.append(name)
            continue
        put(source, "disc/files/" + source.relative_to(disc).as_posix())
    for name in ("main.dol", "boot.bin"):
        put(disc.parent / "sys" / name, "disc/sys/" + name)
    for source in sorted((project / "build").rglob("*")):
        if source.is_file() and not source.name.startswith("."):
            put(source, "mod/" + source.relative_to(project / "build").as_posix())
    put(card, "card-a.raw")
    # the project's aliases name disc files by the path the game asks for: they resolve under disc/files as is
    for source in sorted((ROOT / "port/web").iterdir()):
        if source.suffix in (".html", ".js"):
            shutil.copyfile(source, out / source.name)
    # what someone needs to run the folder elsewhere: a launcher for Windows and a note
    for source in sorted((ROOT / "port/web/export").iterdir()):
        shutil.copyfile(source, out / source.name)
    shutil.copyfile(module, out / "guest.wasm")
    env = {"SOAL_DISC": "disc/files", "SOAL_DOL": "disc/sys/main.dol", "SOAL_SCT_DIR": "mod", "SOAL_CARD": "card-a.raw"}
    if start != "title":
        env["SOAL_SCENE"] = start
    if new_game != OWN_NEW_GAME:
        env["SOAL_NEW_GAME_SCENE"] = new_game
    if not arguments.attract:
        env["SOAL_ATTRACT"] = "0"
    if not arguments.saves:
        env["SOAL_SAVES"] = "0"
    manifest = {"scenes": scenes, "start": start, "new_game": new_game, "env": env, "files": files}
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1) + "\n", encoding="utf-8")

    total = sum(files.values()) + module.stat().st_size
    say(f"exported {len(scenes)} scene{'s' if len(scenes) != 1 else ''} to {out}: {len(files)} files, {total / 1e6:.1f} MB, in {time.time() - began:.0f} s")
    for name in missing:
        say(f"note: not found on the disc or in the project: {name}")
    for scene, after in sorted(leads.items()):
        if after not in scenes:
            say(f"note: scene {scene} goes on to {after}, which is not in the export")
    say(f"serve it: python3 -m http.server --directory {out} 8034")
    say(f"test it:  node tools/port/tests/web.mjs {out} build/web-test")


if __name__ == "__main__":
    main()
