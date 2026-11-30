# Editor roadmap

Plans for later, not started. Written 2026-11-30.

## 1. Set up from the disc, like an installation

Goal: a user who has only the editor and their own disc image can start working.

1. On start, the editor sees that no local environment exists (`paths::locate` finds nothing; today the
   window only says "Extract your disc…", `src/app.rs`) and asks for the disc image.
2. It checks the image is the game: ID `GEAE8P` in the header, and a hash to warn about a damaged image.
3. It extracts every file, `sys/main.dol` included, to the editor's data folder, outside the repository.
4. Optionally it writes the Lua form of the 258 field scripts (seconds; they come out with the names of
   `include/game/script/scpt_names.h`).
5. It makes that folder read-only and records that the environment is ready. The editor never writes
   there: edits go to the project or mod (as `mods/black-moon` does; the port reads edited scripts from
   `SOAL_SCT_DIR`).

What exists:
- `src/project_manager.rs` already extracts a disc, but runs `dtk` from the repository's `build/tools/`.
- `src/disc.rs` already reads a disc's file table (it writes modded discs). With it the editor can extract
  plain ISO/GCM images itself, without `dtk` and without the repository.

Open points:
- Compressed formats (RVZ, WIA, NKit): keep `dtk` (shipped with the editor) or use a library.
- Playing from the editor needs a prebuilt port shipped with it; today the port is built from the
  repository.

## 2. Developer mode: features written in C

Goal: a developer extends the game itself in C. The result does not need to match the original: on PC it
is compiled natively, on GameCube it is a new DOL.

The editor, when it finds a source checkout and the toolchains (the decompilation's compiler, clang for
the port, `dtk`):
- says what is missing and how to install it;
- builds a mod: the port with the mod's C (`tools/port/build.py`), and a new `main.dol` for GameCube
  (`ninja`), packed into a disc image with `src/disc.rs`;
- runs the game with the open scene and mods, and shows build errors. C is written in the developer's own
  IDE; the editor is not a C editor.

State of the code (2026-11-30) that limits this:
- GameCube: the build links C only for units marked as matching, 100 of 449 game units
  (`tools/unit_status.py`, `configure.py`). The other 349 (`main.c`, `map_scene.c`,
  `battle_encounter.c`, ...) come from the original assembly, so editing them does not change the DOL. A
  "mod" build mode must link the C of the units a mod touches even when not matching, as long as the unit
  has all its functions in C. `NON_MATCHING` functions may hide bugs and need testing in game. Code can
  grow: dtk's split keeps relocations and the linker places everything again. The editor should warn when
  a mod touches a unit that cannot be linked from C yet.
- PC: the port already compiles the C natively. It uses `main.dol` for the data not yet in C (globals,
  tables, text; data is about 26% decompiled) and turns functions without C into stubs. The DOL comes from
  the user's disc (step 3 of plan 1), so it is not an extra requirement; it stops being needed only when
  all code and data are in C.

Making C features reach scripters (no compiling on their side):
- Names: a `#define` in `include/game/script/scpt_names.h` already appears in the editor's Lua.
- New commands: the port's Lua VM (`port/host/lua_scene.c`) can register functions next to
  `scene.flag`. If the editor also read a list of new commands declared in C, they would show in its
  completions and tooltips like the names do.
- Original GameCube hardware or Dolphin: new code needs the new DOL above; patching the original DOL with
  PowerPC code is a separate, much larger project.
