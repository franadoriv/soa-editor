#!/bin/bash
# The scene selector that the game still carries, opened by SOAL_SCENE_SELECT (docs/port.md, "The
# scene selector"). Run from anywhere after tools/port/build.py, in Git Bash on Windows or in WSL or
# Linux:
#
#     bash tools/port/tests/select.sh
#
# The run "select" boots with the setting and a card of its own (the user's card is not touched). The
# selector opens where the title's scene would be loaded; the script presses R twice (a hundred
# scenes back each time), UP twice (one forward), RIGHT (the next part) and START. The run "plain"
# boots without the setting. Checks:
#   1. the selector opens at the first entry into the field mode, on the title's scene (299a);
#   2. the presses move it to 199a, 99a, 100a, 101a and 101b;
#   3. while it is open the game draws one short text, for a scene without a name, and nothing else;
#   4. START loads scene 101b, the first room of a new game: its script and its map are read, and
#      the room is drawn;
#   5. without the setting the selector never opens and the title's scene is loaded.
# Needs the user's extracted disc (SOAL_DISC, default build/disc-extract/files). Under a minute.
cd "$(dirname "$0")/../../.." || exit 1
if [ "$(uname -o 2>/dev/null)" = "Msys" ]; then
    soal=./build/port-win/soal.exe; out=build/port-win/tests/select; python=python
else
    soal=./build/port/soal; out=build/port/tests/select; python=python3
fi
tests=tools/port/tests
rm -rf "$out" && mkdir -p "$out/select" "$out/plain"
ulimit -c 0
fail() { echo "FAIL: $1"; exit 1; }

empty="$(dirname "$out")/empty.raw"
[ -f "$empty" ] || $python tools/port/card.py create "$empty" > /dev/null || fail "the card tool made no card"
cp "$empty" "$out/select.raw"
cp "$empty" "$out/plain.raw"
SOAL_SCENE_SELECT=1 SOAL_CARD="$out/select.raw" SOAL_FRAMES=1620 SOAL_TRACE=dvd \
    SOAL_PAD="760-762:R,790-792:R,820-822:UP,850-852:UP,880-882:RIGHT,952-957:START" \
    SOAL_DUMP="$out/select" SOAL_DUMP_FROM=800 SOAL_DUMP_EVERY=100 \
    timeout 300 "$soal" > "$out/select/run.log" 2>&1 &
select=$!
SOAL_CARD="$out/plain.raw" SOAL_FRAMES=1000 SOAL_TRACE=dvd timeout 300 "$soal" > "$out/plain/run.log" 2>&1 &
plain=$!
wait $select || { tail -n 12 "$out/select/run.log" | cut -c1-200; fail "the run \"select\" ended with an error"; }
wait $plain || { tail -n 12 "$out/plain/run.log" | cut -c1-200; fail "the run \"plain\" ended with an error"; }

grep -q "the scene selector opens" "$out/select/run.log" || fail "the selector did not open"
grep "scene selector at" "$out/select/run.log" | sed 's/.*scene selector at scene //' | tr '\n' ' ' > "$out/steps.txt"
[ "$(cat "$out/steps.txt")" = "299a 199a 99a 100a 101a 101b " ] \
    || fail "the selector went through \"$(cat "$out/steps.txt")\", not 299a 199a 99a 100a 101a 101b"
echo "ok: the selector opens on 299a and the controller moves it to 101b"

# frame_stat.py prints the share of the picture that is not black.
$python $tests/frame_stat.py "$out/select" 800 800 | tee "$out/open.txt"
awk '{ for (i = 1; i < NF; i++) if ($i == "lit") { sub("%", "", $(i + 1)); if ($(i + 1) > 0 && $(i + 1) < 2) ok = 1 } } END { exit !ok }' "$out/open.txt" \
    || fail "the open selector does not show one short text on black"
echo "ok: the selector shows its text"

grep -q "the scene selector closes with scene 101b" "$out/select/run.log" || fail "START did not close the selector on 101b"
grep -q "DVD: frame [0-9]*: field/me101b.sct" "$out/select/run.log" || fail "the script of scene 101b was not read"
grep -q "DVD: frame [0-9]*: field/a101b.mld" "$out/select/run.log" || fail "the map of scene 101b was not read"
$python $tests/frame_stat.py "$out/select" 1600 1600 | tee "$out/room.txt"
grep -q "lit 100.0%" "$out/room.txt" || fail "the chosen scene is not drawn"
echo "ok: START loads the chosen scene"

grep -q "scene selector" "$out/plain/run.log" && fail "the selector opened without the setting"
grep -q "DVD: frame [0-9]*: field/me299a.sct" "$out/plain/run.log" || fail "without the setting the title's scene was not loaded"
echo "ok: without the setting the game goes to its title"
