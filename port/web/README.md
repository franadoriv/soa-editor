# The web host

The PC port in a browser: the game module the macOS build links (`build/port-macos/guest.wasm`, the whole
game and the port's host layer as WebAssembly), run unchanged by a host written in JavaScript, with the
picture drawn by WebGL2. The editor's Export window makes an export (tools/soa-editor/README.md, "The Export
window"); from a terminal:

```sh
python3 tools/port/build.py        # on macOS: also leaves build/port-macos/guest.wasm
python3 tools/port/web_export.py --project mods/black-moon --scenes me034z --new-game me034z \
    --out build/web-export/black-moon
python3 -m http.server --directory build/web-export/black-moon 8034      # then http://localhost:8034
```

`--scenes` are the scenes in the export; `--start` is `title` (the default: the logos, the title and its
menu) or one of the scenes; `--new-game` is the scene the title's New Game starts in
(`SOAL_NEW_GAME_SCENE`); `--attract` keeps the demos the title plays before it shows, which are left out
otherwise (`SOAL_ATTRACT=0`); `--saves` keeps the title's menu (New Game, Continue), without which START at
the title begins a new game (`SOAL_SAVES=0`): the browser does not keep the memory card, so there is
nothing to continue.

An export holds the game's code and the disc files it reads. It is for the owner of the disc, like the port
itself: keep it under the ignored `build/`, and do not publish it.

## The files

| File | What it is |
|---|---|
| `index.html` | the page: a canvas, a Start button (or Enter), and `window.__soal`, the run's state for a test |
| `soal.js` | the host: the files, the clock, the keyboard, the sound, the frame's pace, and the module's start |
| `gl.js` | the renderer: `port/host/gfx_gl.c`'s native part in WebGL2 |
| `export/` | copied into every export: `README.txt`, and for Windows `start-windows.bat` with `serve.ps1`, a server for the folder on that computer only (written without a Windows machine to try it on) |

The exporter adds `guest.wasm`, `manifest.json` (the scenes, the settings of the port and the list of
files with their sizes), `disc/`, `mod/` (the project's compiled files) and `card-a.raw` (a new memory
card). `disc/` holds only the files that the title and the chosen scenes read. They are found by running
the port without a window with its file trace on (`SOAL_TRACE=dvd`): once through the title to New Game,
and once for each scene, started directly with A pressed all along, until the game leaves it for another
scene. A scene that goes on to one outside the export is named in a note; in the browser the page says
which file the game waits for. The page takes `?renderer=software` (the port's own rasterizer, exact
and several times too slow), `?mute`, `?frames=N`, `?auto` (start without the button; a page may not play
sound before a click) and any setting of the port (`?SOAL_PAD=900-13000/40:A`).

Space, Enter and a click or a touch on the picture are A as well as their own buttons, to go on in a
dialogue without knowing the controller's layout.

## How it runs

- The module imports WASI's file and clock calls and the twelve calls of `port/macos/main.c`'s host
  (`soal.open`, `frame`, `sound`, `pad`, `gl_state`, `gl_draw`, ...). `soal.js` gives it both.
- The game's code is one long call that never returns. Two of its imports wait: opening a file (it is
  fetched then, whole) and the end of a frame (the next display refresh, at the console's 59.94 Hz). They
  are suspending imports of JavaScript Promise Integration, so the module runs on the page's own thread,
  with no worker, no shared memory and no special HTTP headers. A browser without
  `WebAssembly.Suspending` is refused with a message.
- The files are those of `manifest.json`: their sizes answer the game's questions at once, their bytes are
  fetched when first opened. What the game writes (the memory card) stays in memory, for the session.
- `gl.js` is given what the native renderer is given: the prepared state of the registers, batches of
  clip-space vertices, and the frame buffer's clears, read-backs and presents. It generates one fragment
  shader for each texture environment, in integer arithmetic, as `gfx_gl.c` does.

## Where WebGL2 differs from the native renderer

- **Logic operations** do not exist in WebGL2, and the game needs them: its shadows count volumes in the
  red channel, set and restored with OR and AND. They are done in the fragment shader, on a copy of the
  frame buffer taken before the draw. That is right while the triangles of one draw do not overlap, which
  holds for what the game draws this way (rectangles over the screen).
- **Depth cannot be read** from a frame buffer: the depth texture is drawn into bytes and those are read.
- **Early fragment tests** cannot be asked for: where the console tests depth before texturing, a pixel
  that the alpha test then discards writes no depth here.
- Copies of the frame buffer to a texture go through the module's memory, as in the native renderer: one
  synchronous read of the frame buffer each. The shadows cost two per frame.

## Testing without a window

```sh
node tools/port/tests/web.mjs build/web-export/black-moon build/web-test frames=9000 every=1500 SOAL_PAD=900-13000/40:A
```

serves the export, runs it in a headless Chrome and saves the canvas as PNG files, with the mean time of
a frame in its last line. With `renderer=software` the same frames come from the port's rasterizer, to
compare the two: on the Black Moon scene they differ only along edges, which WebGL2 draws with 4x MSAA
and at twice the size.

The sound is tested without speakers. The last line counts the blocks the page played and dropped and the
times its queue ran dry (`sound.json` has the frame of each and the silence it left); `record=1` also
writes what the page played to `heard.wav`, to compare with the native build's `SOAL_WAV` for the same
`SOAL_PAD`: they are the same samples. `sound=1` runs the page's audio context (Chrome itself is muted),
so that its clock paces the sound as it does for a player. When a computer cannot keep the game's pace
the page says so: the game runs slowly there and its sound breaks up.

## What is missing

- A scene is followed with A pressed and nothing else: files that it reads only after the player walks
  somewhere or chooses something are not found. The battles are not exported.
- The exporter runs the macOS build of the port; there is none for the Windows and Linux builds.
- The memory card is not kept between sessions.
- The canvas is 1280x960 whatever the page's size, and the page has no fullscreen or controller support.
