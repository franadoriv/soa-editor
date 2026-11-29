#!/usr/bin/env python3
"""Exercise the optional PC Lua VM with cooked 32-bit chunks."""

import os
from pathlib import Path
import re
import shlex
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "build/lua" / ("tests-win" if os.name == "nt" else "tests-posix")
sys.path.insert(0, str(ROOT))
from tools.assets.explorer import file_path, load, source_root  # noqa: E402
from tools.assets.lua_to_sct import compile_source  # noqa: E402
from tools.assets.sct_roundtrip import SctFile  # noqa: E402


def linux_command(command, check=True):
    if os.name == "nt":
        wsl_root = subprocess.check_output(
            ["wsl", "-d", "Ubuntu-24.04", "--", "wslpath", "-u", str(ROOT).replace("\\", "/")],
            text=True).strip()
        shell = "cd %s && %s" % (shlex.quote(wsl_root), " ".join(shlex.quote(item) for item in command))
        run = subprocess.run(["wsl", "-d", "Ubuntu-24.04", "--", "bash", "-lc", shell],
                             capture_output=True, text=True)
    else:
        run = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    if check:
        run.check_returncode()
    return run


def cook(target, source, output, runner=False):
    source_rel = source.relative_to(ROOT).as_posix()
    output_rel = output.relative_to(ROOT).as_posix()
    command = ["python3", "tools/lua/build_cooker.py", target, source_rel, output_rel]
    if runner:
        command.append("--runner")
    run = linux_command(command)
    print(run.stdout, end="")


def run_port(chunk, **settings):
    platform = "port-win" if os.name == "nt" else "port"
    binary = ROOT / "build" / platform / ("soal.exe" if os.name == "nt" else "soal")
    env = os.environ.copy()
    env.update(SOAL_FRAMES="4", SOAL_WINDOW="0", SOAL_CARD="none")
    for key in ("SOAL_PAD", "SOAL_POKE", "SOAL_SCT_DIR", "SOAL_DUMP", "SOAL_VIDEO",
                "SOAL_WAV", "SOAL_TRACE", "SOAL_SCENE_SELECT", "SOAL_LUA_CLOCK",
                "SOAL_LUA_CHUNK", "SOAL_LUA_DIR"):
        env.pop(key, None)
    if chunk is not None:
        env["SOAL_LUA_CHUNK"] = str(chunk)
    env.update(settings)
    return subprocess.run([str(binary)], cwd=ROOT, env=env, capture_output=True,
                          text=True, timeout=30)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    source = OUT / "frame.lua"
    source.write_text('local flag = 2000\n'
                      'local previous = scene.flag_is_set(flag)\n'
                      'scene.flag(flag, true)\n'
                      'scene.trace("native-set=" .. (scene.flag_is_set(flag) and "true" or "false"))\n'
                      'scene.flag(flag, false)\n'
                      'scene.trace("native-clear=" .. (scene.flag_is_set(flag) and "true" or "false"))\n'
                      'scene.flag(flag, previous)\n'
                      'scene.trace("start@" .. scene.frame())\n'
                      'scene.wait_retraces(2)\n'
                      'scene.trace("resume@" .. scene.frame())\n', encoding="ascii")
    pc_chunk, ppc_chunk = OUT / "frame.pc32.luac", OUT / "frame.ppc32.luac"
    cook("pc32", source, pc_chunk)
    cook("ppc32", source, ppc_chunk)
    if pc_chunk.read_bytes()[:18] == ppc_chunk.read_bytes()[:18]:
        raise AssertionError("PC and PowerPC chunk headers are identical")

    float_source = OUT / "float.lua"
    float_source.write_text("return { tick = function(x) return x + 0.5 end }\n", encoding="ascii")
    float_chunk = OUT / "float.ppc32.luac"
    cook("ppc32", float_source, float_chunk, runner=True)
    float_rel = float_chunk.relative_to(ROOT).as_posix()
    checked = linux_command(["qemu-ppc", "build/lua/ppc32/abi_runner", float_rel])
    if "ok: PowerPC bytecode loaded and 1 + 0.5 = 1.5" not in checked.stdout:
        raise AssertionError("PowerPC ABI runner did not execute the cooked float expression")
    print(checked.stdout.strip())
    source_rel = float_source.relative_to(ROOT).as_posix()
    rejected = linux_command(["qemu-ppc", "build/lua/ppc32/abi_runner", source_rel], check=False)
    if rejected.returncode == 0 or "Lua source is disabled" not in rejected.stderr:
        raise AssertionError("parser-free PowerPC runtime accepted Lua source")
    print("ok: parser-free PowerPC runtime rejected Lua source")

    run = run_port(pc_chunk, SOAL_LUA_BYTES="32768")
    log = run.stdout + run.stderr
    (OUT / "pc-run.log").write_text(log, encoding="utf-8")
    if run.returncode or "Lua: native-set=true" not in log or "Lua: native-clear=false" not in log or \
            "Lua: start@1" not in log or "Lua: resume@3" not in log or \
            "stopping after 4 frames" not in log:
        raise AssertionError("PC Lua coroutine did not finish as expected")
    peak = re.search(r"Lua: finished; peak allocation (\d+) bytes", log)
    if not peak or int(peak[1]) > 32768:
        raise AssertionError("Lua allocation escaped its configured limit")
    print("ok: PC Lua invoked the native SCT flag commands, yielded two frames and used %s bytes peak" % peak[1])

    run = run_port(ppc_chunk)
    if run.returncode == 0 or "bytecode ABI does not match this PC build" not in run.stdout + run.stderr:
        raise AssertionError("PowerPC bytecode was not rejected by the PC VM")
    print("ok: PC VM rejected PowerPC bytecode before loading it")

    source.write_text("while true do end\n", encoding="ascii")
    infinite = OUT / "infinite.pc32.luac"
    cook("pc32", source, infinite)
    run = run_port(infinite)
    if run.returncode == 0 or "Lua instruction limit exceeded" not in run.stdout + run.stderr:
        raise AssertionError("unbounded Lua loop escaped the per-frame instruction limit")
    print("ok: instruction limit stopped an unbounded loop")

    source.write_text("scene.wait(0/0)\n", encoding="ascii")
    invalid_count = OUT / "invalid-count.pc32.luac"
    cook("pc32", source, invalid_count)
    run = run_port(invalid_count)
    if run.returncode == 0 or "scene.wait requires an integer count" not in run.stdout + run.stderr:
        raise AssertionError("non-finite wait value was not rejected")
    print("ok: a non-finite wait value was rejected")

    disc = source_root(os.environ.get("SOAL_DISC", "build/disc-extract/files"))
    original, _ = load(file_path(disc, "field/me299a.sct"))
    prelude = compile_source("scene.flag(2000, true)\nscene.wait(2)\n"
                             "scene.flag(2000, false)\n", SctFile.from_bytes(original))
    override = OUT / "sct-prelude"
    destination = override / "field/me299a.sct"
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_bytes(prelude.to_bytes())
    monitor_source = OUT / "monitor.lua"
    monitor_source.write_text(
        'scene.wait_retraces(738)\nfor i = 1, 120 do\n'
        '  scene.trace("flag@" .. scene.frame() .. "=" .. '
        '(scene.flag_is_set(2000) and "1" or "0"))\n'
        '  scene.wait_retraces(1)\nend\n', encoding="ascii")
    monitor_chunk = OUT / "monitor.pc32.luac"
    cook("pc32", monitor_source, monitor_chunk)
    run = run_port(monitor_chunk, SOAL_DISC=str(disc), SOAL_SCT_DIR=str(override),
                   SOAL_FRAMES="900", SOAL_TRACE="dvd")
    log = run.stdout + run.stderr
    (OUT / "sct-prelude.log").write_text(log, encoding="utf-8")
    samples = [(int(frame), int(value)) for frame, value in
               re.findall(r"Lua: flag@(\d+)=(\d)", log)]
    transitions = []
    for frame, value in samples:
        if not transitions or value != transitions[-1][1]:
            transitions.append((frame, value))
    if run.returncode or "DVD: SCT override: field/me299a.sct" not in log or \
            [value for _, value in transitions[:3]] != [0, 1, 0] or \
            transitions[2][0] - transitions[1][0] != 4 or "stopping after 900 frames" not in log:
        raise AssertionError("compiled Lua subset did not execute with the measured SCT wait timing")
    print("ok: Lua subset compiled to SCT; native wait(2) kept a flag set for 4 retraces")

    clock_source = OUT / "script-clock.lua"
    clock_source.write_text(
        'local previous = scene.flag_is_set(2001)\n'
        'scene.flag(2001, true)\n'
        'scene.trace("script-start@" .. scene.frame())\n'
        'scene.wait(2)\n'
        'scene.flag(2001, previous)\n'
        'scene.trace("script-end@" .. scene.frame())\n', encoding="ascii")
    clock_chunk = OUT / "script-clock.pc32.luac"
    cook("pc32", clock_source, clock_chunk)
    run = run_port(clock_chunk, SOAL_DISC=str(disc), SOAL_LUA_CLOCK="script", SOAL_FRAMES="900")
    log = run.stdout + run.stderr
    (OUT / "script-clock.log").write_text(log, encoding="utf-8")
    start = re.search(r"Lua: script-start@(\d+)", log)
    end = re.search(r"Lua: script-end@(\d+)", log)
    if run.returncode or not start or not end or int(end[1]) - int(start[1]) != 4 or \
            "stopping after 900 frames" not in log:
        raise AssertionError("Lua script clock did not match the two-tick SCT wait")
    print("ok: Lua script-clock wait(2) also spanned 4 retraces in the field scene")

    scene_directory = OUT / "lua-scenes"
    scene_chunk = scene_directory / "field/me299a.luac"
    scene_chunk.parent.mkdir(parents=True, exist_ok=True)
    scene_chunk.write_bytes(clock_chunk.read_bytes())
    run = run_port(None, SOAL_DISC=str(disc), SOAL_LUA_DIR=str(scene_directory),
                   SOAL_FRAMES="900")
    log = run.stdout + run.stderr
    (OUT / "scene-directory.log").write_text(log, encoding="utf-8")
    start = re.search(r"Lua: script-start@(\d+)", log)
    end = re.search(r"Lua: script-end@(\d+)", log)
    if run.returncode or "Lua: loaded bytecode" not in log or not start or not end or \
            int(end[1]) - int(start[1]) != 4 or "stopping after 900 frames" not in log:
        raise AssertionError("scene-specific Lua chunk did not load and follow the SCT clock")
    print("ok: field scene loaded its own bytecode chunk and ran on the SCT clock")

    first_source = OUT / "first-scene.lua"
    first_source.write_text('scene.trace("first-scene-start")\n'
                            'while true do scene.wait(1) end\n', encoding="ascii")
    cook("pc32", first_source, scene_chunk)
    second_source = OUT / "second-scene.lua"
    second_source.write_text('scene.trace("second-scene-start")\n', encoding="ascii")
    second_chunk = scene_directory / "field/me201a.luac"
    cook("pc32", second_source, second_chunk)
    card = OUT / "transition-card.raw"
    subprocess.run([sys.executable, "tools/port/card.py", "create", str(card)],
                   cwd=ROOT, check=True, capture_output=True)
    run = run_port(None, SOAL_DISC=str(disc), SOAL_LUA_DIR=str(scene_directory),
                   SOAL_CARD=str(card), SOAL_TRACE="dvd",
                   SOAL_PAD="952-957:START,1224-1229:START,1524-1529:START,2124-2500/40:A",
                   SOAL_FRAMES="2500")
    log = run.stdout + run.stderr
    (OUT / "scene-transition.log").write_text(log, encoding="utf-8")
    if run.returncode or log.count("Lua: loaded bytecode") != 2 or \
            log.count("Lua: first-scene-start") != 1 or \
            log.count("Lua: second-scene-start") != 1 or "stopping after 2500 frames" not in log:
        raise AssertionError("scene transition did not replace the active Lua VM")
    print("ok: changing field scenes closed a waiting VM and started the next scene chunk")


if __name__ == "__main__":
    main()
