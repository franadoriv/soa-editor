#!/bin/bash
# The memory card of the port (docs/port.md, "The memory card"). Run from anywhere after
# tools/port/build.py, in Git Bash on Windows or in WSL or Linux:
#
#     bash tools/port/tests/card.sh
#
# Every card is made under the build folder; the user's card (saves/) is not touched.
#   1. An empty slot and a new card give the same title menu, bit for bit; the new card is one the
#      port created, the SDK's library mounts it without complaint, and the card tool finds it sound.
#   2. A card with a file under the game's code and its first save's name (made by the card tool, with
#      no data: a real save is the user's): "Continue" is at full brightness with the cursor beside it,
#      and the cursor moves to "New Game" and back (sprite_check.py --save).
#   3. An unformatted card: the game says so, formats it when told to, and the result is sound, mounts
#      without complaint in a second run, and holds nothing.
#   4. Where the emulator's captures exist (Windows, see below): the card the game formatted here and
#      the one it formatted there differ only in the serial number, the time and their checksums; the
#      title menu and the load screen with the card of step 2 are the emulator's, frame by frame.
# Needs the user's extracted disc (SOAL_DISC, default build/disc-extract/files). About five minutes.
#
# The captures of step 4, made once (tools/port/tests/reference/capture.py; a minute each), with the
# cards this script leaves in build/port-win/tests/card:
#     python tools/port/tests/reference/capture.py card-save --card build/port-win/tests/card/save.raw \
#         --pad "1200-1205:START,1500-1505:START,1800-1805:START,2400-2405:UP,2700-2705:DOWN,3000-3005:A,3600-3605:A" \
#         --frames 2400
#     python tools/port/tests/reference/capture.py card-format --card build/port-win/tests/card/blank.raw \
#         --pad "1200-1205:START,1500-1505:START,1800-1805:START,2400-2405:A,3000-3005:LEFT,3600-3605:A" \
#         --frames 2300
cd "$(dirname "$0")/../../.." || exit 1
if [ "$(uname -o 2>/dev/null)" = "Msys" ]; then
    soal=./build/port-win/soal.exe; out=build/port-win/tests/card; python=python
else
    soal=./build/port/soal; out=build/port/tests/card; python=python3
fi
disc="${SOAL_DISC:-build/disc-extract/files}"
tests=tools/port/tests
rm -rf "$out" && mkdir -p "$out"
ulimit -c 0
menu="1000-1004:START,2000-2004:START"
fail() { echo "FAIL: $1"; exit 1; }

# run NAME CARD FRAMES PAD [DUMP_FROM [EVERY]]: a headless run with that card; frames and log in $out/NAME.
run() {
    mkdir -p "$out/$1"
    SOAL_CARD="$2" SOAL_FRAMES="$3" SOAL_PAD="$4" SOAL_TRACE=card SOAL_DUMP="$out/$1" \
    SOAL_DUMP_FROM="${5:-2400}" SOAL_DUMP_EVERY="${6:-1}" timeout 600 "$soal" > "$out/$1/run.log" 2>&1 \
        || { tail -n 5 "$out/$1/run.log"; fail "the run \"$1\" ended with an error"; }
}

echo "1. an empty slot and a new card"
run none none 2402 "$menu"
run new "$out/new.raw" 2402 "$menu"
grep -q "created .*new.raw, 16 megabits, formatted" "$out/new/run.log" || fail "the port did not create the card"
grep -q "slot A mounted: result 0" "$out/new/run.log" || fail "the library did not accept the new card"
grep -q "slot A mounted" "$out/none/run.log" && fail "something was mounted in an empty slot"
$python $tests/frame_diff.py "$out/none/frame-002400.png" "$out/new/frame-002400.png" --limit 0 \
    || fail "the title menu differs between an empty slot and an empty card"
$python tools/port/card.py check "$out/new.raw" || fail "the new card is not sound"
echo "ok: an empty card changes nothing, and is sound"

echo "2. a card with a save"
$python tools/port/card.py create "$out/save.raw" > /dev/null || fail "the card tool could not create a card"
$python tools/port/card.py add-empty "$out/save.raw" GEAE 8P SA_LEGENDS.000 3 || fail "the card tool could not add a file"
cp "$out/save.raw" "$out/save-work.raw"
run save "$out/save-work.raw" 2602 "$menu,2450-2454:UP,2550-2554:DOWN" 2400 50
grep -q "slot A mounted: result 0" "$out/save/run.log" || fail "the library did not accept the card tool's card"
$python $tests/sprite_check.py "$out/save/frame-002400.png" "$disc/title/ts900000.mld" --save \
    || fail "\"Continue\" is not enabled with the cursor beside it"
$python $tests/sprite_check.py "$out/save/frame-002500.png" "$disc/title/ts900000.mld" --save --cursor 0 > "$out/save/up.txt" \
    || { cat "$out/save/up.txt"; fail "the cursor did not move up to \"New Game\""; }
$python $tests/sprite_check.py "$out/save/frame-002600.png" "$disc/title/ts900000.mld" --save > "$out/save/down.txt" \
    || { cat "$out/save/down.txt"; fail "the cursor did not move back down to \"Continue\""; }
cmp -s "$out/save.raw" "$out/save-work.raw" || fail "looking at the card changed it"
echo "ok: \"Continue\" is enabled, and the cursor moves to \"New Game\" and back"

echo "3. an unformatted card"
$python -c "open('$out/blank.raw', 'wb').write(b'\\xff' * (16 * 0x20000))"
cp "$out/blank.raw" "$out/format-work.raw"
run format "$out/format-work.raw" 3302 "$menu,2500-2504:A,2800-2804:LEFT,3000-3004:A" 3300
grep -q "slot A mounted: result -6" "$out/format/run.log" || fail "the library did not find the card broken"
[ "$(grep -c "slot A erase 8192 bytes" "$out/format/run.log")" = 5 ] || fail "formatting did not erase the five system blocks"
[ "$(grep -c "slot A write 8192 bytes" "$out/format/run.log")" = 5 ] || fail "formatting did not write the five system blocks"
$python tools/port/card.py check "$out/format-work.raw" || fail "the card the game formatted is not sound"
$python tools/port/card.py list "$out/format-work.raw" | grep -q "251 of 251 blocks free" || fail "the formatted card is not empty"
run formatted "$out/format-work.raw" 1100 "$menu" 1098
grep -q "slot A mounted: result 0" "$out/formatted/run.log" || fail "the formatted card does not mount"
echo "ok: the game formats the card, and it is sound and empty"

echo "4. against the emulator"
if [ "$python" != python ] || ! $python -c "import PIL" 2> /dev/null; then
    echo "skipped: the captures are compared on Windows, with PIL"
    exit 0
fi
done_any=0
theirs=build/reference/card-format/GC/MemoryCardA.USA.raw
if [ -f "$theirs" ]; then
    $python - "$out/format-work.raw" "$theirs" <<'EOF' || fail "the card formatted here differs from the emulator's"
import sys
ours, theirs = (open(path, "rb").read() for path in sys.argv[1:3])
allowed = set(range(0, 20)) | set(range(508, 512))  # the serial number, the time, the header's checksums
differing = [i for i in range(max(len(ours), len(theirs))) if i >= min(len(ours), len(theirs)) or ours[i] != theirs[i]]
stray = [i for i in differing if i not in allowed]
print("%d of %d bytes differ from the card the game formatted in the emulator, %d of them outside the serial "
      "number, the time and the header's checksums" % (len(differing), len(ours), len(stray)))
sys.exit(1 if stray or not differing else 0)
EOF
    done_any=1
fi
if [ -d build/reference/card-save/Dump/Frames ]; then
    # The same input as the capture's, at the port's moments (reference/title.sh explains them); the
    # geometry shifted as for every comparison with the Direct3D backend.
    mkdir -p "$out/video"
    SOAL_CARD="$out/save-work.raw" SOAL_PIXEL_SHIFT=62 SOAL_FRAMES=4000 \
    SOAL_PAD="952-957:START,1224-1229:START,1524-1529:START,2124-2129:UP,2424-2429:DOWN,2724-2729:A,3324-3329:A" \
    SOAL_VIDEO="$out/video/video.rgb" timeout 900 "$soal" > "$out/video/run.log" 2>&1 || fail "the recorded run ended with an error"
    echo "the title menu with the save: the cursor at \"Continue\", up, down"
    $python $tests/reference/frames.py card-save "$out/video/video.rgb" 780 1370 -12 --reach 2 --step 5 --mean 1.0 --share 1.0 \
        || fail "the title menu with a save differs from the emulator's"
    # Two screens that stand still, once they are up; each takes the emulator longer to load, so
    # the port's frame for the capture's frame N is N-42 in the first and N-82 in the second.
    echo "the load screen (\"Continue\" chosen)"
    $python $tests/reference/frames.py card-save "$out/video/video.rgb" 1480 1620 -42 --reach 4 --step 10 --mean 1.0 --share 1.0 \
        || fail "the load screen differs from the emulator's"
    echo "the list of the card's files (slot A chosen)"
    $python $tests/reference/frames.py card-save "$out/video/video.rgb" 1820 2280 -82 --reach 6 --step 20 --mean 1.0 --share 1.0 \
        || fail "the list of the card's files differs from the emulator's"
    rm -f "$out/video/video.rgb"
    done_any=1
fi
[ $done_any = 1 ] && echo "ok: the emulator agrees" || echo "skipped: no captures (see the head of this script)"
exit 0
