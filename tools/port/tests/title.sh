#!/bin/bash
# Headless test of the port up to the title menu (docs/port.md). Run from the repository root after
# tools/port/build.py, in Git Bash on Windows (tests build/port-win/soal.exe) or in WSL or Linux (tests
# build/port/soal):
#
#     bash tools/port/tests/title.sh
#
# It starts the game, presses START during the opening and again on the title screen, and checks:
#   1. the run ends normally;
#   2. the frame of the title menu is drawn (its hash is printed, to compare between runs);
#   3. every texture that frame used equals the asset explorer's decoding of the disc's files
#      (texture_check.py);
#   4. the menu's sprites (logo, licence lines, the two items, the cursor) are where the game's tables
#      put them and look as an independent decoder and filter predict (sprite_check.py);
#   5. the whole frame, sky and clouds included, equals a redraw of the traced draws by a second
#      rasterizer, and every corner equals its recomputation from position, matrix and projection
#      (frame_check.py);
#   6. the sound output contains the title music as an independent decoder gives it (music_check.py);
#   7. on Windows: the same run live (a window opens for 40 seconds, muted) draws that frame on the
#      graphics card as the software rasterizer drew it (frame_diff.py). TITLE_LIVE=0 leaves this step
#      out: it needs a desktop that is not locked (a locked session gives no window an OpenGL pixel
#      format; the run then hangs until its timeout).
# Needs the user's extracted disc (SOAL_DISC, default build/disc-extract/files). About two minutes.
# The memory card slots are empty here (SOAL_CARD=none); tools/port/tests/card.sh is the card's test.
cd "$(dirname "$0")/../../.." || exit 1
if [ "$(uname -o 2>/dev/null)" = "Msys" ]; then
    soal=./build/port-win/soal.exe; out=build/port-win/tests/title; python=python
else
    soal=./build/port/soal; out=build/port/tests/title; python=python3
fi
disc="${SOAL_DISC:-build/disc-extract/files}"
rm -rf "$out" && mkdir -p "$out"
ulimit -c 0
export SOAL_CARD=none

SOAL_FRAMES=2402 SOAL_PAD=1000-1004:START,2000-2004:START SOAL_TRACE=gx,draw,vertex,textures \
SOAL_DUMP="$out" SOAL_DUMP_EVERY=1 SOAL_DUMP_FROM=2400 SOAL_WAV="$out/sound.wav" \
    timeout 300 "$soal" > "$out/run.log" 2>&1
status=$?
if [ $status -ne 0 ]; then
    echo "FAIL: the port ended with status $status"
    tail -n 5 "$out/run.log"
    exit 1
fi
echo "ok: the port ran 2402 video frames"

frame="$out/frame-002400.png"
if [ ! -f "$frame" ]; then
    echo "FAIL: no frame was dumped at retrace 2400"
    exit 1
fi
$python tools/port/tests/frame_stat.py "$out" 2400 2400 | tee "$out/frame.txt"
if ! grep -q "lit 100.0%" "$out/frame.txt"; then
    echo "FAIL: the title menu frame has unlit pixels"
    exit 1
fi
echo "ok: title menu frame, sha1 $(sha1sum "$frame" | cut -d' ' -f1)"

$python tools/port/tests/texture_check.py "$out" "$disc/title/title0.mld" "$disc/title/ts900000.mld" \
    || { echo "FAIL: a texture of the frame differs from the asset explorer's decoding"; exit 1; }
echo "ok: textures"

$python tools/port/tests/sprite_check.py "$frame" "$disc/title/ts900000.mld" \
    || { echo "FAIL: a sprite of the title menu differs from the prediction"; exit 1; }
echo "ok: sprites"

$python tools/port/tests/frame_check.py "$frame" "$out/run.log" "$out" \
    || { echo "FAIL: the frame differs from its redraw by the second rasterizer"; exit 1; }
echo "ok: whole frame"

# The 13 seconds of title music before the second START (the menu's own sound plays over it after).
$python tools/port/tests/music_check.py "$out/sound.wav" "$disc/sound/m02_L.dsp" "$disc/sound/m02_R.dsp" \
    --seconds 13 | tee "$out/music.txt" | tail -n 3
grep -q "^OK" "$out/music.txt" || { echo "FAIL: the title music is not in the sound output"; exit 1; }
echo "ok: title music"

if [ "$python" = python ] && [ "${TITLE_LIVE:-1}" = 0 ]; then
    echo "skipped: the live OpenGL frame (TITLE_LIVE=0)"
elif [ "$python" = python ]; then
    mkdir -p "$out/gl"
    SOAL_WINDOW=1 SOAL_MUTE=1 SOAL_FRAMES=2402 SOAL_PAD=1000-1004:START,2000-2004:START \
    SOAL_DUMP="$out/gl" SOAL_DUMP_EVERY=1 SOAL_DUMP_FROM=2400 timeout 120 "$soal" > "$out/gl/run.log" 2>&1 \
        || { echo "FAIL: the live run ended with an error or hung (is the desktop locked? see TITLE_LIVE)"; tail -n 5 "$out/gl/run.log"; exit 1; }
    grep -q "drawing with OpenGL" "$out/gl/run.log" || { echo "FAIL: the live run did not draw with OpenGL"; exit 1; }
    $python tools/port/tests/frame_diff.py "$frame" "$out/gl/frame-002400.png" \
        || { echo "FAIL: the OpenGL frame differs from the software rasterizer's"; exit 1; }
    echo "ok: OpenGL frame"
fi
