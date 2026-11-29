#!/usr/bin/env python3
"""Boot a standalone GameCube Lua probe in Dolphin, capture its window and read the outcome.

The probe fills its screen with green (OK), red (FAIL) or blue (DISABLED), so the outcome is read from
the pixels; the capture is also saved as a PNG under ignored build/lua/gc. Windows only: the desktop
must be unlocked for the window to render.
"""

import argparse
import collections
import ctypes
from pathlib import Path
import subprocess
import sys
import time

from ctypes import wintypes

from PIL import Image


ROOT = Path(__file__).resolve().parents[2]
DOLPHIN = ROOT / "build/tools/dolphin/Dolphin-x64/Dolphin.exe"
OUT = ROOT / "build/lua/gc"
USER = OUT / "dolphin-window-capture"
IMAGES = {
    "enabled": OUT / "gc_disc_probe.gcm",
    "disabled": OUT / "gc_disc_probe_disabled.gcm",
    "embedded": OUT / "gc_probe.dol",
}
STATES = {0: "fail", 1: "ok", 2: "disabled"}  # dominant channel: red, green, blue
CALLBACK = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
WINDOWS = ctypes.windll.user32
GDI = ctypes.windll.gdi32
HANDLE = ctypes.c_void_p
for function, result, arguments in (
        (WINDOWS.GetDC, HANDLE, [HANDLE]),
        (WINDOWS.ReleaseDC, ctypes.c_int, [HANDLE, HANDLE]),
        (WINDOWS.GetClientRect, wintypes.BOOL, [HANDLE, ctypes.POINTER(wintypes.RECT)]),
        (WINDOWS.PrintWindow, wintypes.BOOL, [HANDLE, HANDLE, wintypes.UINT]),
        (GDI.CreateCompatibleDC, HANDLE, [HANDLE]),
        (GDI.CreateCompatibleBitmap, HANDLE, [HANDLE, ctypes.c_int, ctypes.c_int]),
        (GDI.SelectObject, HANDLE, [HANDLE, HANDLE]),
        (GDI.DeleteObject, wintypes.BOOL, [HANDLE]),
        (GDI.DeleteDC, wintypes.BOOL, [HANDLE]),
        (GDI.GetDIBits, ctypes.c_int, [HANDLE, HANDLE, wintypes.UINT, wintypes.UINT, ctypes.c_void_p,
                                       ctypes.c_void_p, wintypes.UINT])):
    function.restype, function.argtypes = result, arguments
PW_CLIENTONLY_FULLCONTENT = 1 | 2  # client area, composed content even when the window is covered


class BitmapInfoHeader(ctypes.Structure):
    _fields_ = [("biSize", wintypes.DWORD), ("biWidth", wintypes.LONG), ("biHeight", wintypes.LONG),
                ("biPlanes", wintypes.WORD), ("biBitCount", wintypes.WORD),
                ("biCompression", wintypes.DWORD), ("biSizeImage", wintypes.DWORD),
                ("biXPelsPerMeter", wintypes.LONG), ("biYPelsPerMeter", wintypes.LONG),
                ("biClrUsed", wintypes.DWORD), ("biClrImportant", wintypes.DWORD)]


def grab(window):
    """Capture a window's client area through PrintWindow, so another window on top does not matter."""
    rect = wintypes.RECT()
    if not WINDOWS.GetClientRect(window, ctypes.byref(rect)) or rect.right <= 0 or rect.bottom <= 0:
        return None
    width, height = rect.right, rect.bottom
    screen = WINDOWS.GetDC(window)
    memory = GDI.CreateCompatibleDC(screen)
    bitmap = GDI.CreateCompatibleBitmap(screen, width, height)
    previous = GDI.SelectObject(memory, bitmap)
    try:
        if not WINDOWS.PrintWindow(window, memory, PW_CLIENTONLY_FULLCONTENT):
            return None
        header = BitmapInfoHeader(ctypes.sizeof(BitmapInfoHeader), width, -height, 1, 32, 0, 0, 0, 0, 0, 0)
        pixels = ctypes.create_string_buffer(width * height * 4)
        if GDI.GetDIBits(memory, bitmap, 0, height, pixels, ctypes.byref(header), 0) != height:
            return None
        return Image.frombuffer("RGB", (width, height), pixels.raw, "raw", "BGRX", 0, 1)
    finally:
        GDI.SelectObject(memory, previous)
        GDI.DeleteObject(bitmap)
        GDI.DeleteDC(memory)
        WINDOWS.ReleaseDC(window, screen)


def find_window(pid):
    matches = []

    @CALLBACK
    def visit(hwnd, _):
        owner = ctypes.c_ulong()
        WINDOWS.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and WINDOWS.IsWindowVisible(hwnd):
            title = ctypes.create_unicode_buffer(256)
            WINDOWS.GetWindowTextW(hwnd, title, len(title))
            if title.value.startswith("Dolphin "):
                matches.append(hwnd)
        return True

    WINDOWS.EnumWindows(visit, 0)
    return matches[0] if len(matches) == 1 else None


def classify(image):
    """Return ok, fail or disabled when one saturated color covers a quarter of the frame, else None."""
    rgb = image.convert("RGB")
    width, height = rgb.size
    votes = collections.Counter()
    samples = 0
    for y in range(1, 12):
        for x in range(1, 16):
            pixel = rgb.getpixel((x * width // 16, y * height // 12))
            samples += 1
            channel = max(range(3), key=lambda c: pixel[c])
            others = [pixel[c] for c in range(3) if c != channel]
            if pixel[channel] >= 100 and pixel[channel] - max(others) >= 60:
                votes[STATES[channel]] += 1
    if not votes:
        return None
    state, count = votes.most_common(1)[0]
    return state if count * 4 >= samples else None


def boot(name, timeout=20.0):
    """Boot one probe image, wait for its outcome color and return (state, png path)."""
    image = IMAGES[name]
    if not DOLPHIN.is_file() or not image.is_file():
        raise SystemExit("Build the GameCube probe (.\\make build lua-gc) and place Dolphin under "
                         "build/tools/dolphin first")
    config = USER / "Config"
    config.mkdir(parents=True, exist_ok=True)
    (config / "Dolphin.ini").write_text(
        "[Core]\nCPUThread = False\nSkipIPL = True\nGFXBackend = D3D\n"
        "[Interface]\nConfirmStop = False\nUsePanicHandlers = False\n"
        "[Analytics]\nEnabled = False\nPermissionAsked = True\n"
        "[AutoUpdate]\nUpdateTrack =\n", encoding="utf-8")
    path = OUT / ("gc_probe_" + name + ".png")
    process = subprocess.Popen([str(DOLPHIN), "-u", str(USER), "-b", "-e", str(image)],
                               cwd=DOLPHIN.parent)
    try:
        deadline = time.monotonic() + timeout
        window = None
        while time.monotonic() < deadline and process.poll() is None:
            window = find_window(process.pid)
            if window:
                break
            time.sleep(0.2)
        if window is None:
            raise RuntimeError("Dolphin did not open a unique render window")
        state, previous, capture = None, None, None
        while time.monotonic() < deadline and process.poll() is None:
            capture = grab(window) or capture
            state = classify(capture) if capture is not None else None
            if state is not None and state == previous:
                break
            previous = state
            time.sleep(0.25)
        if capture is not None:
            capture.save(path)
        return state, path
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disabled", action="store_true", help="boot the disc without lua.enable")
    parser.add_argument("--image", choices=sorted(IMAGES), help="which probe to boot (default: enabled)")
    parser.add_argument("--expect", choices=sorted(STATES.values()),
                        help="exit with status 1 unless this outcome is read")
    args = parser.parse_args()
    name = args.image or ("disabled" if args.disabled else "enabled")
    state, path = boot(name)
    print("%s: %s (capture %s)" % (name, state or "no outcome color", path.relative_to(ROOT)))
    if args.expect and state != args.expect:
        sys.exit(1)


if __name__ == "__main__":
    main()
