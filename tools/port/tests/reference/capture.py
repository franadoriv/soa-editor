#!/usr/bin/env python3
"""Capture the game's first minutes with the Dolphin emulator, as a reference for the port (Windows).

    python tools/port/tests/reference/capture.py NAME [--backend B] [--frames N] [--seconds N]
                                                  [--first POLL | --pad SCRIPT | --no-input]
                                                  [--card IMAGE] [--fast-disc] [--corrected]
                                                  [--image DISC] [--dir FOLDER]

Runs Dolphin on the user's disc image with a settings folder of its own, build/reference/NAME (emptied
first; ignored by git), no memory card, unlimited speed, and dumps every frame it presents as a PNG
(NAME/Dump/Frames/framedump_N.png) and the sound processor's output (NAME/Dump/Audio/*dspdump.wav).
It is stopped from outside after --frames frames or --seconds seconds, so the WAV headers stay
unfinished (reference/sound.py reads them anyway).

The input is a generated movie: START held for 12 controller polls every 600 polls from poll --first
on (default 2400). The game polls twice a retrace, so that is START for 6 retraces every 300 from
retrace 1200 on: the first press ends the opening, the second skips the title's entrance, the third
opens the menu; START does nothing in the menu. --no-input leaves the controller alone. --pad gives
the input in the port's own form instead (SOAL_PAD, docs/port.md): `first[-last][/period]:BUTTON[+BUTTON]`,
comma-separated, in retraces, with the buttons A B X Y Z L R START UP DOWN LEFT RIGHT and the main
stick as STICK_UP STICK_DOWN STICK_LEFT STICK_RIGHT; with a period the buttons are held for the first
five retraces of every period.

--image: another disc image than the user's .rvz (a modified one, for instance). --dir: the settings and
capture folder, instead of build/reference/NAME.

--card: a memory card image for slot A (a copy is used, NAME/GC/MemoryCardA.USA.raw, and stays there
with what the game wrote to it); without it the slot is empty.

--backend: "D3D" (default: fast, the frame is RGB as drawn), "OGL", "Vulkan", or "Software Renderer"
(about a sixth of real time; closest to the hardware, and its frames went through the console's video
encoding, see reference/frames.py --xfb).
--fast-disc: no emulation of the disc drive's speed. --corrected: dump at the aspect-corrected size
(640x528) instead of the frame buffer's own (640x480).

Dolphin is not part of the repository: unpack a release into build/tools/dolphin (so that
build/tools/dolphin/Dolphin-x64/Dolphin.exe exists) or name the program with --dolphin. Nothing of the
capture may be committed: the frames and the sound are game content.
"""
import argparse
import pathlib
import shutil
import struct
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parents[4]


def movie(path, polls, press):
    """A .dtm of `polls` controller polls; press(i) says whether START is held at poll i."""
    header = bytearray(256)
    header[0:4] = b"DTM\x1a"
    header[4:10] = b"GEAE8P"
    header[0x0B] = 1                                  # controller 1 plugged in
    struct.pack_into("<Q", header, 0x0D, 1 << 40)     # frame count: more than will run
    struct.pack_into("<Q", header, 0x15, polls)       # input count
    struct.pack_into("<Q", header, 0xED, 1 << 60)     # tick count: never the reason to stop
    body = bytearray()
    for i in range(polls):
        body += bytes([1 if press(i) else 0, 0x40, 0, 0, 128, 128, 128, 128])  # 0x40: controller connected
    path.write_bytes(bytes(header) + bytes(body))


# A poll's first two bytes in a .dtm: which bit each button is.
BUTTONS = {"START": (0, 0x01), "A": (0, 0x02), "B": (0, 0x04), "X": (0, 0x08), "Y": (0, 0x10), "Z": (0, 0x20),
           "UP": (0, 0x40), "DOWN": (0, 0x80), "LEFT": (1, 0x01), "RIGHT": (1, 0x02), "L": (1, 0x04), "R": (1, 0x08)}


# The main stick pushed fully one way, as the port's script pushes it (port/host/pad.c): which of a
# poll's bytes (4 is X, 5 is Y; 128 is the middle) and its value.
STICK = {"STICK_LEFT": (4, 128 - 80), "STICK_RIGHT": (4, 128 + 80), "STICK_DOWN": (5, 128 - 80), "STICK_UP": (5, 128 + 80)}


def scripted_movie(path, script):
    """A .dtm from the port's input script; the game polls twice a retrace."""
    spans = []
    for item in script.split(","):
        span, names = item.split(":")
        span, _, period = span.partition("/")
        first, _, last = span.partition("-")
        first, last, period = int(first), int(last or first), int(period or 0)
        bits, stick = [0, 0], {}
        for name in names.split("+"):
            if name in STICK:
                stick[STICK[name][0]] = STICK[name][1]
            else:
                byte, bit = BUTTONS[name]
                bits[byte] |= bit
        if period:
            for start in range(first, last + 1, period):
                spans.append((start * 2, (min(start + 4, last) + 1) * 2, bits, stick))
        else:
            spans.append((first * 2, (last + 1) * 2, bits, stick))
    polls = max(span[1] for span in spans) + 60 * 600
    header = bytearray(256)
    header[0:4] = b"DTM\x1a"
    header[4:10] = b"GEAE8P"
    header[0x0B] = 1
    struct.pack_into("<Q", header, 0x0D, 1 << 40)
    struct.pack_into("<Q", header, 0x15, polls)
    struct.pack_into("<Q", header, 0xED, 1 << 60)
    body = bytearray(bytes([0, 0x40, 0, 0, 128, 128, 128, 128]) * polls)
    for first, end, bits, stick in spans:
        for poll in range(first, end):
            body[poll * 8] |= bits[0]
            body[poll * 8 + 1] |= bits[1]
            for byte, value in stick.items():
                body[poll * 8 + byte] = value
    path.write_bytes(bytes(header) + bytes(body))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("name")
    parser.add_argument("--frames", type=int, default=2500)
    parser.add_argument("--seconds", type=int, default=600)
    parser.add_argument("--backend", default="D3D")
    parser.add_argument("--first", type=int, default=2400)
    parser.add_argument("--no-input", action="store_true")
    parser.add_argument("--pad")
    parser.add_argument("--card")
    parser.add_argument("--fast-disc", action="store_true")
    parser.add_argument("--corrected", action="store_true")
    parser.add_argument("--dolphin", default=str(ROOT / "build" / "tools" / "dolphin" / "Dolphin-x64" / "Dolphin.exe"))
    parser.add_argument("--image", help="the disc image (default: the .rvz in orig/GEAE8P)")
    parser.add_argument("--dir", help="the settings and capture folder (default: build/reference/NAME)")
    args = parser.parse_args()

    program = pathlib.Path(args.dolphin)
    if not program.is_file():
        sys.exit("no Dolphin at %s (see this file's header)" % program)
    image = pathlib.Path(args.image).resolve() if args.image else next((ROOT / "orig" / "GEAE8P").glob("*.rvz"), None)
    if image is None or not image.is_file():
        sys.exit("no disc image: orig/GEAE8P/*.rvz, or --image")
    user = pathlib.Path(args.dir).resolve() if args.dir else ROOT / "build" / "reference" / args.name
    if user.exists():
        shutil.rmtree(user)
    (user / "Config").mkdir(parents=True)
    if args.card:
        (user / "GC").mkdir()
        shutil.copyfile(args.card, user / "GC" / "MemoryCardA.USA.raw")
    (user / "Config" / "Dolphin.ini").write_text("""[Core]
EmulationSpeed = 0.00000000
SlotA = %d
SlotB = 255
SIDevice0 = 6
SIDevice1 = 0
SIDevice2 = 0
SIDevice3 = 0
CPUThread = False
SkipIPL = True
FastDiscSpeed = %s
GFXBackend = %s
[Movie]
DumpFrames = True
DumpFramesSilent = True
[DSP]
DSPThread = False
DumpAudio = True
DumpAudioSilent = True
Backend = No Audio Output
Volume = 0
[Interface]
ConfirmStop = False
UsePanicHandlers = False
OnScreenDisplayMessages = False
[Analytics]
Enabled = False
PermissionAsked = True
[AutoUpdate]
UpdateTrack =
""" % (1 if args.card else 255, args.fast_disc, args.backend), encoding="utf-8")
    (user / "Config" / "GFX.ini").write_text("""[Settings]
InternalResolution = 1
DumpFramesAsImages = True
FrameDumpsResolutionType = %d
ShowFPS = False
""" % (1 if args.corrected else 2), encoding="utf-8")
    command = [str(program), "-u", str(user), "-b", "-e", str(image)]
    if args.pad:
        scripted_movie(user / "start.dtm", args.pad)
        command += ["-m", str(user / "start.dtm")]
    elif not args.no_input:
        first = args.first
        movie(user / "start.dtm", 60 * 600, lambda i: i >= first and (i - first) % 600 < 12)
        command += ["-m", str(user / "start.dtm")]
    process = subprocess.Popen(command, cwd=program.parent)
    frames = user / "Dump" / "Frames"
    started = time.time()
    count = 0
    while time.time() - started < args.seconds and process.poll() is None:
        time.sleep(5)
        count = len(list(frames.glob("*.png"))) if frames.is_dir() else 0
        print("%4d s: %d frames" % (time.time() - started, count), flush=True)
        if count >= args.frames:
            break
    if process.poll() is None:
        subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True)
    print("done: %d frames in %s" % (count, frames))
    return 0


if __name__ == "__main__":
    sys.exit(main())
