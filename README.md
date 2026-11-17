# Skies of Arcadia Legends decompilation

A decompilation of *Skies of Arcadia Legends* (GameCube, USA release, game ID `GEAE8P`) into C, with two
targets built from the same source:

- **Matching build**: rebuilds the original executable byte for byte.
- **PC port**: the game's code compiled natively, with a platform layer in place of the GameCube libraries.

This repository contains no game content. You need your own copy of the game.

## Original files

Everything here is checked against the USA release, disc 1, revision 0:

| File | Size (bytes) | CRC32 | MD5 | SHA-1 |
|---|---|---|---|---|
| Disc image (as ISO) | | `23e347b6` | `3e7fa5033c4a2704434fb6ba98195ecd` | `46105320553c858f25fafc5fd357566b505a4940` |
| `sys/main.dol` | 3,166,656 | `c1786013` | `938e5178df43daa1aa6ae314ee5ca0ea` | `8c0e278126fa3b0173400fdb632038172743cc13` |

All of the game's code is in `sys/main.dol`; the disc has no other executable modules.

## Status

- The matching build links a `main.dol` identical to the original.
- 4,916 of the executable's 7,118 functions are built from C that compiles to the original code (42% of
  the code by size). The rest is built from disassembly until its C matches.
- Every one of the 5,352 functions of the game's own code has a C version: 3,171 match the original; the
  other 2,181 are written, and the PC port uses them, but they do not compile to the same instructions yet.
- The SDK, the C runtime, MetroTRK and MusyX are built from C borrowed from other decompilation projects
  (see [extern/README.md](extern/README.md)).
- Most function, variable and file names are descriptive names given while reading the code. Only a small
  part are original names, recovered from strings in the executable.
- PC port: on Windows it runs in a window with sound, the keyboard and an XInput controller. It boots to
  the title menu, starts a new game, plays through the opening and the first battle, and saves and loads.
  It is incomplete and has not been played through. On Linux it builds and runs without a window.

## Building

Requirements: Python 3.12 and Ninja on the PATH, and an internet connection the first time: the compiler
and the other tools are downloaded into `build/`.

1. Put your disc image in `orig/GEAE8P/` (see [orig/README.md](orig/README.md)).
2. From the repository root:

   ```sh
   python configure.py
   ninja
   ```

The build takes `sys/main.dol` out of your image, splits it, compiles the sources and links
`build/GEAE8P/main.dol`. It must end with `build/GEAE8P/main.dol: OK`.

## PC port

The port needs the output of the matching build and the files of the disc, extracted once:

```sh
build/tools/dtk disc extract "orig/GEAE8P/<your image>" build/disc-extract
python tools/port/build.py
```

- **Windows**: needs LLVM's clang (the installer's default folder, or `BECC_CLANG`) and the 32-bit C
  libraries of Visual Studio's build tools. The program is `build/port-win/soal.exe`.
- **Linux**: needs `clang-18 llvm-18 lld-18 gcc-multilib`. The program is `build/port/soal`; it runs without
  a window, for a number of frames (`SOAL_FRAMES`) and writes frames as images when asked (`SOAL_DUMP`).

Keyboard: Enter is START; Z, X, A, S are A, B, X, Y; C is Z; Q and W are L and R; the arrow keys are the
control pad; T, F, G, H the main stick; I, J, K, L the C stick; Escape quits. An XInput controller maps as
it is laid out, with the triggers as L and R and the right shoulder button as Z.

Settings are environment variables. The ones most used:

| Setting | Meaning | Default |
|---|---|---|
| `SOAL_SCALE` | the window's size in multiples of 640x480 | 2 |
| `SOAL_MUTE` | 1 plays at no volume | 0 |
| `SOAL_CARD` | the memory card image of slot A | `saves/card-a.raw` |
| `SOAL_SCENE_SELECT` | 1 opens the game's own scene selector at each entry into the field | off |
| `SOAL_FRAMES` | stop after this many frames | run on |

`bash tools/port/tests/title.sh`, `card.sh`, `select.sh` and `newgame.sh` test the port without a window
(Git Bash on Windows).

## Tools

- [tools/assets](tools/assets/README.md): reads the files of the disc without the game. It lists and
  decompresses them, exports textures, banners and sounds, and disassembles the field scripts.
- [tools/soa-editor](tools/soa-editor/README.md): a native viewer for the scripts and the models, with FBX
  export.
