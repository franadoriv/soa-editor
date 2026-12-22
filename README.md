<p align="center">
  <img src="docs/images/title.jpg" width="640" alt="The title screen of Skies of Arcadia Legends, drawn by this project's port of the game in a browser">
</p>

# Skies of Arcadia Legends: editor and decompilation

An editor for the scenes of *Skies of Arcadia Legends* (GameCube, USA release, game ID `GEAE8P`), and the
decompilation of the game that it stands on.

**The goal is the editor**: open a scene of the game the way an engine editor shows one, change it or write
a new one, press Play, and export the result. The decompilation is the means. Because the game's code is
rebuilt from C and runs natively on a PC, Play and Export run the game itself with your scenes in place of
the disc's, instead of an imitation of it.

![The editor's Scene workspace with Pirate Isle open](docs/images/editor-scene.png)

This repository contains no files of the game. You need your own copy of the game for everything here.
The pictures on this page are screenshots.

## The editor

[tools/soa-editor](tools/soa-editor/README.md) is a native application written in Rust. It opens one scene at
a time, and a scene is what the game loads for it: a map with its objects, a script and its dialogues. Work
is kept in a mod project, apart from the disc's files, which the editor only reads.

| | |
|---|---|
| ![An object selected in the scene](docs/images/editor-inspector.png) | ![A scene's script as Lua](docs/images/editor-script.png) |
| **Scene and Inspector.** Every object where the game places it. Select one to move it, duplicate it, change its textures, and see the script and the dialogue behind it. | **Script.** The game's field scripts as Lua source, with named commands. Save compiles the script into the project. |
| ![The dialogues of a scene](docs/images/editor-dialogs.png) | ![A character model with its motions](docs/images/editor-models.png) |
| **Dialogs.** The messages a scene shows, by speaker, with a preview of the game's text box. | **Models.** Textured models with their skeletons and motions, and export to FBX. |

What it does today:

- **Edits scenes**: moves and adds objects on a map, replaces textures with imported PNG files, and edits
  scripts and dialogues.
- **Makes new scenes**: a new script on the map of an existing scene, with its own dialogue.
- **Plays them**: Play (F5) starts the PC port in the open scene, without the logos or the title, and the
  editor follows the script as it runs.
- **Exports them**: the Export window makes a folder that runs in a browser (WebGL2) with the scenes you
  choose and only the disc files they read. A project can also be written into a copy of your disc image
  (`--project-disc`).

![The Export window](docs/images/editor-export.png)

To try it, extract your disc and build the port as the sections below describe, then:

```sh
cargo run --release --manifest-path tools/soa-editor/Cargo.toml
```

The editor opens on its projects and says there what it still needs: the game's files, and the PC port for
Play. Its [README](tools/soa-editor/README.md) describes every part of the window, and its
[roadmap](tools/soa-editor/ROADMAP.md) what is planned: setting up from a disc image alone, and mods
written in C.

## What it stands on

Two targets are built from the same C source:

- **Matching build**: rebuilds the original executable byte for byte.
- **PC port**: the game's code compiled natively, with a platform layer in place of the GameCube
  libraries. It is what the editor runs for Play and for Export.

## Original files

Everything here is checked against the USA release, disc 1, revision 0:

| File | Size (bytes) | CRC32 | MD5 | SHA-1 |
|---|---|---|---|---|
| Disc image (as ISO) | | `23e347b6` | `3e7fa5033c4a2704434fb6ba98195ecd` | `46105320553c858f25fafc5fd357566b505a4940` |
| `sys/main.dol` | 3,166,656 | `c1786013` | `938e5178df43daa1aa6ae314ee5ca0ea` | `8c0e278126fa3b0173400fdb632038172743cc13` |

All of the game's code is in `sys/main.dol`; the disc has no other executable modules.

## Status

- The matching build links a `main.dol` identical to the original.
- 4,917 of the executable's 7,118 functions are built from C that compiles to the original code (42% of
  the code by size). The rest is built from disassembly until its C matches.
- Every one of the 5,352 functions of the game's own code has a C version: 3,172 match the original; the
  other 2,180 are written, and the PC port uses them, but they do not compile to the same instructions yet.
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
- **macOS (Apple Silicon)** uses SDL3 for the window, audio and controls, with OpenGL hardware rendering
  and 4× MSAA by default. The build preserves the game's 32-bit memory layout through WebAssembly and
  compiles it ahead of time to ARM64. The executable embeds that compiled code.

On macOS, finish the matching build and extract the disc as shown above. Then install the tools and set
`WASI_SDK_PATH` to the extracted ARM64 macOS SDK from [WASI SDK 34](https://github.com/WebAssembly/wasi-sdk/releases/tag/wasi-sdk-34).

```sh
brew install wabt wasmtime sdl3
export WASI_SDK_PATH=/path/to/wasi-sdk-34.0-arm64-macos
python3.12 tools/port/build.py
open 'build/port-macos/Skies of Arcadia Legends.app'
```

For terminal output, run `./build/port-macos/soal` from the repository root.

- **Web (prototype)**: the macOS build's game module runs in a browser with a host in JavaScript and WebGL2.
  The editor's Export window (Project → Export…) makes a folder to serve over HTTP with the scenes chosen
  from a mod project and only the disc files they and the title read; `tools/port/web_export.py` is the
  same from a terminal. [port/web/README.md](port/web/README.md) has how it works, how to test it without a
  window, and what is missing.

Keyboard: Enter is START; Z, X, A, S are A, B, X, Y; C is Z; Q and W are L and R; the arrow keys are the
control pad; T, F, G, H the main stick; I, J, K, L the C stick; Escape quits. An XInput controller maps as
it is laid out, with the triggers as L and R and the right shoulder button as Z.

Settings are environment variables. The ones most used:

| Setting | Meaning | Default |
|---|---|---|
| `SOAL_SCALE` | the window's size in multiples of 640x480 | 2 |
| `SOAL_MUTE` | 1 plays at no volume | 0 |
| `SOAL_GFX` | `soft` uses the software rasterizer | `gl` |
| `SOAL_MSAA` | MSAA samples on macOS, `0` disables antialiasing | 4 |
| `SOAL_CARD` | the memory card image of slot A | `saves/card-a.raw` |
| `SOAL_SCENE_SELECT` | 1 opens the game's own scene selector at each entry into the field | off |
| `SOAL_SCENE` | start in this scene (`me201a`) about a second after launch, without the logos, the title or its menus | off |
| `SOAL_NEW_GAME_SCENE` | the title's New Game starts in this scene instead of the game's first one | off |
| `SOAL_ATTRACT` | 0 leaves out the demos the title plays before it shows | 1 |
| `SOAL_SAVES` | 0 is a build without saved games: START at the title begins a new game, without the menu | 1 |
| `SOAL_SCT_TRACE` | file for the trace of the running field script, read by the editor | off |
| `SOAL_SCT_DIR` | root directory of replacement or new disc files (scripts, maps), with `aliases.txt` for a new scene's map | off |
| `SOAL_LUA_CHUNK` | a 32-bit PC Lua 5.2.4 bytecode chunk run as an auxiliary coroutine | off |
| `SOAL_LUA_DIR` | root directory of scene chunks named `field/*.luac` | off |
| `SOAL_LUA_CLOCK` | `retrace` or the game's `script` update clock | `script` with `SOAL_LUA_DIR`, otherwise `retrace` |
| `SOAL_FRAMES` | stop after this many frames | run on |

`bash tools/port/tests/title.sh`, `card.sh`, `select.sh` and `newgame.sh` test the port without a window
(Git Bash on Windows).

The asset explorer's `sct_lua` command exports SCT as a restricted Lua-syntax listing and reassembles it
byte for byte. `SOAL_SCT_DIR` lets the port load an edited SCT from a separate directory. `SOAL_LUA_DIR`
loads a matching bytecode chunk when a field SCT loads and closes its VM on scene unload. The optional Lua
VM offers `scene.frame()`, `scene.wait(frames)` (script updates), `scene.wait_retraces(count)` and
`scene.trace(text)` as an auxiliary
coroutine; its flag API calls the game's SCT command dispatcher, while other scene commands are pending.
`tools/lua/build_cooker.py` builds PC32 and
PowerPC32 bytecode cookers in WSL/Linux, and `tools/lua/test_vm.py` checks their ABI and the PC VM.
`tools/assets/lua_to_sct.py` compiles literal flag and wait calls into a loop prelude in an existing SCT;
other Lua statements are rejected. Two standalone GameCube DOLs built with devkitPPC run a cooked
PowerPC32 chunk in Dolphin, one embedded and one read from a separate file on a test disc; integration
with the game and full scene replacement remain open.

## Tools

- [tools/assets](tools/assets/README.md): reads the files of the disc without the game. It lists and
  decompresses them, exports textures, banners and sounds, and disassembles the field scripts.
- [tools/soa-editor](tools/soa-editor/README.md): the editor: scenes, scripts, dialogues and models, Play in
  the PC port, and export.
- [tools/lua](tools/lua): Lua bytecode cookers, PC VM tests and standalone GameCube VM probes.

## License

This project's own work is under the [MIT license](LICENSE): use it, change it, share it and sell it, as long
as the copyright and license notice stays with it. Code borrowed from other projects keeps its own license:
[extern/README.md](extern/README.md) lists it for the libraries, and `tools/ninja_syntax.py` is under the
Apache License 2.0.

The license covers this project's contributions only. *Skies of Arcadia Legends*, its code and its content belong
to their owners, and nothing here grants rights to them.
