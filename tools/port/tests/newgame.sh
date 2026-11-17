#!/bin/bash
# A new game up to the first room the player walks in, a save made there and that save loaded
# (docs/port.md, "A new game, measured"). Run from anywhere after tools/port/build.py, in Git Bash on
# Windows or in WSL or Linux:
#
#     bash tools/port/tests/newgame.sh
#
# Every card is made under the build folder; the user's card (saves/) is not touched. The empty card
# the runs start from is made once and kept beside this test's folder (empty.raw): a new card has a
# serial number of its own, and with the same card the save comes out the same, byte for byte, every
# time.
#
# Two runs side by side start a new game with that card and tap A every 40 retraces through the
# opening, the scene on the deck, the first battle and the scenes after it, until the player stands in
# the first room. The run "play" draws only the frames it dumps (one in 40), as every headless run
# does; it then pushes the stick, asks for the save screen and saves. The run "every" draws every frame
# from just before the change to the battle and stops after it. A third run, "load", continues from
# the saved card. Checks:
#   1. the runs end normally: 19,100 retraces of a new game without a fault;
#   2. the game read the first room's map from the disc (a101b);
#   3. the scene on the deck has its colours: more blue than red. The game draws its shadows there by
#      counting in the red channel with logic operations (gfx_raster.c, logic_of); without them the
#      scene comes out red;
#   4. the change to the battle shows the screen the game captured: in "play" the capture falls in a
#      frame that was not being drawn and is drawn after all (gfx_fifo.c, "frames that are not
#      drawn"), and the frames after it equal those of "every" bit for bit;
#   5. in the first room the picture stands still while nothing is pressed and changes when the stick
#      is pushed: the player walks;
#   6. the game saves: its save screen writes three blocks of data, and the card tool finds the card
#      sound, with one file under the game's code. The save screen is asked for by setting the two
#      words that the script command of a save point sets (SOAL_POKE, port/host/vi.c); everything
#      after that is the game's. (The first room has a save point; the script does not walk to it);
#   7. the game loads that save: "Continue", the slot, the file, "Yes", and the first room's map is
#      read again and drawn; loading leaves the card as it was;
#   8. on Windows: the run "load" again, live (a window opens for 80 seconds, muted), draws the room
#      after loading on the graphics card as the software rasterizer drew it: a scene with the
#      shadows' logic operations. TITLE_LIVE=0 leaves this step out, as in title.sh (a locked desktop);
#   9. where the emulator's captures exist (Windows, see below): the battle's result screen and the
#      first room are the emulator's pictures, and so are the save's line in the list of files and
#      the room after loading, when the emulator loads the save this script made.
# The retraces below are those of the game as it runs today; a change that moves a scene moves them.
# Needs the user's extracted disc (SOAL_DISC, default build/disc-extract/files). About three minutes,
# five on Windows.
#
# The captures of step 9, made once after a first run of this script (tools/port/tests/reference/
# capture.py; six and five minutes; 2 GB and 0.7 GB), from the empty card and from the card with the
# save that the script leaves behind; it says so when the second capture is of another save:
#     python tools/port/tests/reference/capture.py newgame --card build/port-win/tests/empty.raw \
#         --pad "1200-1205:START,1500-1505:START,1800-1805:START,2400-60000/40:A" --frames 9500 --seconds 1100
#     python tools/port/tests/reference/capture.py saved --card build/port-win/tests/newgame/play.raw \
#         --pad "1200-1205:START,1500-1505:START,1800-1805:START,2400-2405:A,3000-3005:A,3600-3605:A,4200-4205:A" \
#         --frames 2600 --seconds 400
cd "$(dirname "$0")/../../.." || exit 1
if [ "$(uname -o 2>/dev/null)" = "Msys" ]; then
    soal=./build/port-win/soal.exe; out=build/port-win/tests/newgame; python=python
else
    soal=./build/port/soal; out=build/port/tests/newgame; python=python3
fi
tests=tools/port/tests
rm -rf "$out" && mkdir -p "$out/play" "$out/every" "$out/load"
ulimit -c 0
fail() { echo "FAIL: $1"; exit 1; }
menu="952-957:START,1224-1229:START,1524-1529:START"
# A through everything, the stick, then A for the slot, the file and "Yes" on the save screen.
pad="$menu,2124-17300/40:A,17500-17700:STICK_UP,18160-18164:A,18460-18464:A,18760-18764:A"
captured=11910 # the retrace of the frame the game captures for the change to the battle

empty="$(dirname "$out")/empty.raw"
[ -f "$empty" ] || $python tools/port/card.py create "$empty" > /dev/null || fail "the card tool made no card"
cp "$empty" "$out/play.raw"
cp "$empty" "$out/every.raw"
SOAL_CARD="$out/play.raw" SOAL_FRAMES=19100 SOAL_PAD="$pad" SOAL_POKE="17960:803473B4=1,17960:803473B0=0" \
    SOAL_TRACE=gx,dvd,card SOAL_DUMP="$out/play" SOAL_DUMP_FROM=11400 SOAL_DUMP_EVERY=40 \
    timeout 900 "$soal" > "$out/play/run.log" 2>&1 &
play=$!
SOAL_CARD="$out/every.raw" SOAL_FRAMES=$((captured + 92)) SOAL_PAD="$pad" SOAL_TRACE=gx SOAL_DUMP="$out/every" \
    SOAL_DUMP_FROM=$((captured - 20)) SOAL_DUMP_EVERY=1 timeout 900 "$soal" > "$out/every/run.log" 2>&1 &
every=$!
wait $play || { tail -n 12 "$out/play/run.log" | cut -c1-200; fail "the run \"play\" ended with an error"; }
wait $every || { tail -n 12 "$out/every/run.log" | cut -c1-200; fail "the run \"every\" ended with an error"; }
echo "ok: a new game ran 19,100 retraces"

grep -q "DVD: frame [0-9]*: field/a101b.mld" "$out/play/run.log" || fail "the first room's map was not read"
echo "ok: the first room was loaded"

# frame_stat.py ends a line with the mean red, green and blue.
$python $tests/frame_stat.py "$out/play" 11400 11600 | tee "$out/deck.txt"
awk '{ n++; if ($NF < $(NF - 2) + 20) bad = 1 } END { exit (bad || n < 2) }' "$out/deck.txt" \
    || fail "the scene on the deck is not blue: the shadows' logic operations?"
echo "ok: the scene on the deck has its colours"

# The capture is the one copy whose rows are those of a 1024-wide texture (8192 bytes).
capture=$(grep "copy to texture at .* row of 8192 bytes" "$out/play/run.log" | head -n 1 | sed 's/.*GX: frame \([0-9]*\):.*/\1/')
[ "$capture" = "$captured" ] || fail "the game captured the screen at retrace \"$capture\", not $captured: has a scene moved?"
grep -q "frame $captured is drawn after all" "$out/play/run.log" \
    || fail "the capture's frame was not drawn late in the run \"play\""
grep -q "frame $captured is drawn after all" "$out/every/run.log" \
    && fail "the capture's frame was drawn late in the run \"every\""
shown=0
for n in $(seq $((captured + 2)) 2 $((captured + 90))); do
    f=$(printf "frame-%06d.png" "$n")
    [ -f "$out/play/$f" ] || continue
    $python $tests/frame_diff.py "$out/play/$f" "$out/every/$f" --limit 0 \
        || fail "the captured screen differs between a frame drawn late and one drawn in its turn ($f)"
    shown=$((shown + 1))
done
[ $shown -gt 0 ] || fail "no frame was dumped while the captured screen is shown"
echo "ok: the change to the battle shows the captured screen, drawn late or in its turn"

# Retraces 17360 and 17440: A is no longer tapped and the stick is not pushed yet. 17840: after it.
$python $tests/frame_diff.py "$out/play/frame-017360.png" "$out/play/frame-017440.png" --limit 3 \
    || fail "the picture of the first room changes while nothing is pressed"
if $python $tests/frame_diff.py "$out/play/frame-017440.png" "$out/play/frame-017840.png" --limit 20 > "$out/walk.txt"; then
    cat "$out/walk.txt"
    fail "the picture of the first room does not change when the stick is pushed"
fi
sed 's/: FAIL$/: changed, as it should/' "$out/walk.txt"
echo "ok: the player walks"

for block in 00A000 00C000 00E000; do
    grep -q "slot A write 8192 bytes at $block" "$out/play/run.log" || fail "the game did not write the save's block at $block"
done
$python tools/port/card.py check "$out/play.raw" || fail "the card is not sound after the save"
$python tools/port/card.py list "$out/play.raw" | tee "$out/card.txt"
grep -q "GEAE 8P .* 3 blocks" "$out/card.txt" || fail "the card does not hold the game's save"
[ "$(grep -c "GEAE 8P" "$out/card.txt")" = 1 ] || fail "the card holds more than one file"
echo "ok: the game saved"

cp "$out/play.raw" "$out/load.raw"
SOAL_CARD="$out/load.raw" SOAL_FRAMES=4700 SOAL_PAD="$menu,2124-2128:A,2724-2728:A,3324-3328:A,3924-3928:A" \
    SOAL_TRACE=dvd,card SOAL_DUMP="$out/load" SOAL_DUMP_FROM=2600 SOAL_DUMP_EVERY=40 \
    timeout 600 "$soal" > "$out/load/run.log" 2>&1 \
    || { tail -n 12 "$out/load/run.log" | cut -c1-200; fail "the run \"load\" ended with an error"; }
grep -q "DVD: frame [0-9]*: field/a101b.mld" "$out/load/run.log" || fail "loading the save did not bring the first room back"
$python $tests/frame_stat.py "$out/load" 4560 4640 | tee "$out/loaded.txt"
grep -q "lit 100.0%" "$out/loaded.txt" || fail "nothing is drawn after loading the save"
cmp -s "$out/play.raw" "$out/load.raw" || fail "loading changed the card"
echo "ok: the game loaded its save"

if [ "$python" = python ] && [ "${TITLE_LIVE:-1}" = 0 ]; then
    echo "skipped: the live OpenGL frames (TITLE_LIVE=0)"
elif [ "$python" = python ]; then
    mkdir -p "$out/gl"
    cp "$out/play.raw" "$out/gl.raw"
    SOAL_WINDOW=1 SOAL_MUTE=1 SOAL_CARD="$out/gl.raw" SOAL_FRAMES=4642 \
    SOAL_PAD="$menu,2124-2128:A,2724-2728:A,3324-3328:A,3924-3928:A" \
    SOAL_DUMP="$out/gl" SOAL_DUMP_FROM=4500 SOAL_DUMP_EVERY=40 timeout 300 "$soal" > "$out/gl/run.log" 2>&1 \
        || { echo "FAIL: the live run ended with an error or hung (is the desktop locked? see TITLE_LIVE)"; tail -n 5 "$out/gl/run.log"; exit 1; }
    grep -q "drawing with OpenGL" "$out/gl/run.log" || fail "the live run did not draw with OpenGL"
    for f in frame-004560.png frame-004640.png; do
        $python $tests/frame_diff.py "$out/load/$f" "$out/gl/$f" --limit 3 \
            || fail "the OpenGL frame of the room after loading differs from the software rasterizer's ($f)"
    done
    echo "ok: OpenGL frames of the room after loading"
fi

if [ "$python" != python ] || ! python -c "import PIL" 2> /dev/null; then
    echo "skipped: the captures are compared on Windows, with PIL"
    exit 0
fi
if [ ! -f build/reference/newgame/Dump/Frames/framedump_8400.png ]; then
    echo "skipped: no capture build/reference/newgame (see this script's header)"
else
    echo "the battle's result screen"
    $python $tests/reference/nearest.py newgame "$out/play" 14800 15800 7100 7300 --limit 2.5 --sheet "$out/result.png" \
        || fail "the result screen differs from the emulator's"
    echo "the first room"
    $python $tests/reference/nearest.py newgame "$out/play" 17040 17280 8250 8500 --limit 4 --sheet "$out/room.png" \
        || fail "the first room differs from the emulator's"
    echo "ok: the emulator agrees about the new game"
fi
if [ ! -f build/reference/saved/Dump/Frames/framedump_2400.png ]; then
    echo "skipped: no capture build/reference/saved (see this script's header)"
elif ! cmp -s "$out/play.raw" build/reference/saved/GC/MemoryCardA.USA.raw; then
    echo "skipped: the capture build/reference/saved is of another save than this run's; make it again"
else
    echo "the save in the list of files"
    $python $tests/reference/nearest.py saved "$out/load" 2880 3280 1400 1650 --limit 1.5 --sheet "$out/list.png" \
        || fail "the list of files differs from the emulator's"
    echo "the room after loading"
    $python $tests/reference/nearest.py saved "$out/load" 4320 4640 2150 2590 --limit 4 --sheet "$out/loaded.png" \
        || fail "the room after loading differs from the emulator's"
    echo "ok: the emulator loads the save the port's game wrote, and shows what the port shows"
fi
