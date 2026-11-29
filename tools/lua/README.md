# Lua bytecode tools

The PC port includes an optional Lua 5.2.4 VM. `SOAL_LUA_CHUNK` loads one 32-bit, little-endian bytecode file
for a probe. `SOAL_LUA_DIR` loads a separate chunk for each field scene: for `field/example.sct`, place
`field/example.luac` below that directory. The VM closes on scene unload and loads a new chunk after the next
SCT loads; if no matching chunk exists, the original SCT runs alone. Do not set both options. The current API is:

```lua
scene.trace("started at frame " .. scene.frame())
scene.wait_retraces(2)
scene.trace("resumed at frame " .. scene.frame())
```

The VM links a bytecode-only core; the lexer, parser and code generator are omitted. It uses at most 256 KiB
of live allocations by default (`SOAL_LUA_BYTES` changes the limit) and stops
a coroutine that executes 100,000 instructions without yielding. `scene.flag(index, value)` calls the game's
SCT dispatcher for opcodes 17 and 18; `scene.flag_is_set(index)` reads the result. The index must be an integer
from 0 to 27327 and the value a Boolean. This first native bridge handles only flags. The Lua coroutine runs
alongside the game's SCT interpreter and does not replace its scene scheduler.
`scene.wait(frames)` counts actual SCT update ticks; `scene.wait_retraces(count)` counts video retraces.
`scene.script_tick()` and `scene.frame()` expose the two counters. `SOAL_LUA_CHUNK` starts on the first
retrace by default; set `SOAL_LUA_CLOCK=script` to start it on the first SCT update. `SOAL_LUA_DIR` defaults
to that script clock, so a scene chunk starts when its field script updates.

The cookers are built from `extern/lua/src` into ignored `build/lua/`. Run these commands in WSL or Linux with
`gcc-multilib`, `powerpc-linux-gnu-gcc` and `qemu-ppc` installed:

```sh
python3 tools/lua/build_cooker.py pc32 build/lua/example.lua build/lua/pc32/example.luac
python3 tools/lua/build_cooker.py ppc32 build/lua/example.lua build/lua/ppc32/example.luac
python3 tools/lua/test_vm.py
```

`pc32` chunks load in the 32-bit PC port. `ppc32` chunks use PowerPC Linux's 32-bit big-endian ABI and are
validated by the parser-free QEMU runner in `test_vm.py`. The standalone GameCube probe also accepts a
`ppc32` chunk and computes `1 + 0.5 = 1.5` under Dolphin 2609. Both loaders check the 18-byte Lua chunk
header before loading, so using the wrong target reports an ABI error.

On Windows, with WSL Ubuntu-24.04, Docker Desktop and the official devkitPro image available, build the
standalone GameCube probe with:

```powershell
python tools/lua/build_gc.py
```

`tools/lua/build_gc.py` pins the `devkitpro/devkitppc` image by digest, cooks the sample `ppc32` chunk in
WSL, builds the parser-free Lua archive with devkitPPC/libogc, and links `build/lua/gc/gc_probe.dol` (the
chunk embedded). It also links `gc_disc_probe.dol`, which reads `probe.luac` from the disc, and packs it
twice: `gc_disc_probe.gcm` holds an empty file named `lua.enable`, `gc_disc_probe_disabled.gcm` does not.
Both images carry the same DOL; without `lua.enable` the probe does not load the chunk. The GCM builder
reads `apploader.img` and `bi2.bin` from the user's local `extracted/GEAE8P/sys`; those files and the GCMs
are never committed. The sample source is `tools/lua/gc_probe.lua`; it contains no game data.

The probe fills its screen with one color for its outcome, green for OK, red for FAIL and blue for
DISABLED, and prints a line on it (`OK: waited 2 retraces; result 1.5; peak 2845 bytes` for the sample).
`python tools/lua/test_gc_probe.py` builds the probes, boots them in Dolphin from `build/tools/dolphin`,
and checks the result from each window's captured screen color.

1. The embedded DOL and the disc with `lua.enable` return OK.
2. The disc without `lua.enable` returns DISABLED.
3. A failing chunk packed with `--disc-only` returns FAIL while the disc DOL retains its SHA-256.
   The test packs the sample chunk again afterwards.

The test takes about a minute and needs an unlocked desktop. The captures are kept as
`build/lua/gc/gc_probe_<name>.png`. One probe can be booted and read by itself:

```powershell
python tools/lua/capture_gc_probe.py --image disabled --expect disabled
```

The capture uses `PrintWindow` with full content, so other windows on top do not matter; a plain screen
grab of the window returned black once a second Dolphin had been started.

To change the external script without rebuilding the DOL, write a Lua source under ignored `build/lua/`
that uses the probe's `scene.wait_retraces(count)` API and returns a number. Repack the discs with:

```powershell
python tools/lua/build_gc.py --source build/lua/my_scene.lua --disc-only
```

This recompiles only the PowerPC bytecode and the GCMs. The probe opens no standard library: only
`scene.wait_retraces` exists. It limits one wait to 1,000 retraces, total waits to 10,000 retraces,
coroutine resumes to 100, instructions between yields to 100,000, Lua live allocations to 256 KiB, and the
chunk to 2 MiB. The GameCube probe does not provide the PC port's native flag bridge or the retail SCT
update clock, and it is not a hook in the retail game.

Keep authored source and compiled chunks under ignored `build/` or outside the repository. No disc data is
needed to build a cooker; running the PC port or its test requires the user's local disc files.
