#!/bin/bash
# The port's first minute against captures of the Dolphin emulator (docs/port.md, "Against an
# emulator"): the logos, the opening's first seconds, the title screen and its menu, and the sound.
# Git Bash on Windows, from anywhere, after tools/port/build.py:
#
#     bash tools/port/tests/reference/title.sh
#
# Needs PIL (pip install pillow) and two captures, made once (capture.py; about 2 and 10 minutes):
#
#     python tools/port/tests/reference/capture.py d3d
#     python tools/port/tests/reference/capture.py soft --backend "Software Renderer" --frames 2200
#
# The port runs twice at the same time, headless, with START pressed where the captures have it
# relative to the picture (see below): once as it is, once with its geometry moved a sixteenth of a
# pixel up and left (SOAL_PIXEL_SHIFT=62), which is where Dolphin's hardware backends put it. Checks:
#   1. the two logo screens against the software renderer's capture;
#   2. the opening's first second (the narration's first line fading in) against it;
#   3. every frame of the title against the Direct3D capture, with the shifted run: the sky fading
#      in, the logo, the blinking "PRESS START", the menu, the sky going from day to sunset to night;
#   4. one title frame in 25 against the software renderer's capture, through the video encoding;
#   5. the sound against the Direct3D capture's (the title music; the same sound processor output).
# About ten minutes. Nothing here is committed: captures and recordings are game content, under build/.
#
# The input. capture.py presses START for 6 retraces every 300 from retrace 1200 on. The emulator
# counts retraces from power-on and takes about four seconds to load before its first frame; the port
# loads at once, and it loads the title in 32 retraces less. So the port gets START at retraces 952
# (where the capture's first press falls in the opening), 1224, and then every 300; with that its
# frame N-12 shows what the capture's frame N shows from the title on, its frame N+2 in the opening,
# and its frame N or a few later in the logos (it shows the second logo nine frames longer).
cd "$(dirname "$0")/../../../.." || exit 1
soal=./build/port-win/soal.exe
out=build/port-win/tests/reference
here=tools/port/tests/reference
for capture in d3d soft; do
    if [ ! -d "build/reference/$capture/Dump/Frames" ]; then
        echo "no capture build/reference/$capture: see the head of this script"
        exit 1
    fi
done
rm -rf "$out" && mkdir -p "$out/plain" "$out/shifted"
export SOAL_CARD=none # as the captures: no memory card
pad="952-957:START"
for start in $(seq 1224 300 6000); do
    pad="$pad,$start-$((start + 5)):START"
done
SOAL_FRAMES=4500 SOAL_PAD="$pad" SOAL_VIDEO="$out/plain/video.rgb" SOAL_WAV="$out/plain/sound.wav" \
    timeout 1200 "$soal" > "$out/plain/run.log" 2>&1 &
plain=$!
SOAL_FRAMES=4500 SOAL_PAD="$pad" SOAL_PIXEL_SHIFT=62 SOAL_VIDEO="$out/shifted/video.rgb" \
    timeout 1200 "$soal" > "$out/shifted/run.log" 2>&1 &
shifted=$!
wait $plain || { echo "FAIL: the port's run ended with an error"; tail -n 5 "$out/plain/run.log"; exit 1; }
wait $shifted || { echo "FAIL: the port's shifted run ended with an error"; tail -n 5 "$out/shifted/run.log"; exit 1; }
echo "ok: the port ran 4500 retraces twice"
status=0

echo "1. the logos, against the software renderer"
python $here/frames.py soft "$out/plain/video.rgb" 10 340 0 --reach 12 --step 10 --xfb --mean 0.5 --share 0.5 || status=1
echo "2. the opening's first second, against the software renderer"
python $here/frames.py soft "$out/plain/video.rgb" 446 472 2 --reach 2 --step 2 --xfb --mean 0.5 --share 0.5 || status=1
echo "3. every frame of the title, against Direct3D (the port with its geometry shifted)"
python $here/frames.py d3d "$out/shifted/video.rgb" 508 2250 -12 --reach 1 --mean 1.0 --share 1.0 \
    --sheet "$out/title.png" || status=1
echo "4. one title frame in 25, against the software renderer"
python $here/frames.py soft "$out/plain/video.rgb" 510 2160 -12 --reach 1 --step 25 --xfb --mean 1.5 --share 0.5 || status=1
echo "5. the sound, against Direct3D's capture"
# The port's first START is 248 retraces earlier than the capture's, and its title loads faster.
python $here/sound.py d3d "$out/plain/sound.wav" --around -4.8 --from 22 --to 70 --step 6 --limit 0.99 || status=1
rm -f "$out/plain/video.rgb" "$out/shifted/video.rgb"   # two gigabytes each
[ $status -eq 0 ] && echo "ok: the port's first minute agrees with the emulator's" || echo "FAIL"
exit $status
