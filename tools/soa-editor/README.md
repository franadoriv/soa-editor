# Skies of Arcadia Legends editor

A native Rust application (egui) for looking at the game's data the way an engine editor would. It opens one
scene at a time, and a scene is made of what the game loads for it:

- its **map**, with every object where the game places it; objects can be moved and added;
- its **script** (`field/*.sct`), as Lua source that you edit, save and compile into a mod project;
- its **dialogues**, the messages the script shows.

Beside the scene, **Models** previews textured models and their animations from MLD files and exports them to FBX.

The editor reads an extracted disc at run time and shows its contents, dialogue and models included, on screen.
It never writes game content into the repository: `--render` and the FBX export write under the ignored
`extracted/assets-output/`, and a mod project (default `mods/main`) is under the ignored `mods/`.

## Build and run

Run the editor and its unit tests from the repository root.

```sh
cargo run --release --manifest-path tools/soa-editor/Cargo.toml
cargo test --release --manifest-path tools/soa-editor/Cargo.toml
```

Or from this folder:

```powershell
cd tools/soa-editor
cargo run --release                                  # opens the editor, on its projects
cargo run --release -- --open me002a.sct --goto 11051  # a script, scrolled to a word address
cargo run --release -- --open me201a.sct --edit      # a script's Lua source (in the default project)
cargo run --release -- --project mods/intro          # another mod project
cargo run --release -- --project-build mods/main     # compile every script of a project; exit 1 on errors
cargo run --release -- --play me201a                 # compile the project, start the PC port in that scene
cargo run --release -- --open me201a.sct --run       # open its Lua and press Play
cargo run --release -- --scene me101b --object 4113  # that scene's map, object selected
cargo run --release -- --project-disc mods/main --image DISC.iso
                                                     # and write mods/main/build/<game id>.iso with them
cargo run --release -- --open player.mld             # a model file
cargo run --release -- --check                       # decode every script; totals; exit 1 on problems
cargo run --release -- --dump me002a.sct             # the readable listing as text, for terminals and scripts
cargo run --release -- --lua me201a.sct              # one script as Lua source (stdout)
cargo run --release -- --lua-check                   # every script to Lua text and back, byte for byte
cargo run --release -- --lua-check --lua-out lua     # the same, writing extracted/assets-output/lua/*.lua
cargo run --release -- --lua-compile me201a.lua mod/field/me201a.sct   # Lua text to extracted/assets-output/…
cargo run --release -- --models-check                # decode every MLD model, texture and motion
cargo run --release -- --objects player.mld          # one model's object tree as text
cargo run --release -- --render player.mld --motion 1 --frame 10 --out models/player.png
cargo run --release -- --render player.mld --node 51 --skeleton --out models/hand.png
cargo run --release -- --fbx player.mld               # model, skeleton, skin, textures, motions: one FBX
cargo run --release -- --fbx-check                    # export every model in memory and check the skinning
cargo test --release
```

By default the disc is looked up in `build/disc-extract/` (where the repository's README extracts it), then
`extracted/`, two levels above this folder (the repository's), then in the same places beside the working
directory. `--root` takes such a folder, an extraction root (`extracted/GEAE8P`) or its `files/` folder, and so
does File → Disc and project folders… in the window (Browse… opens a folder picker). The folder loaded is
remembered for the next run; `--root` overrides it. While no disc is found, the main screen and the Library
say so and offer to choose the folder.

The editor keeps no index or copy of the disc's contents: the file lists come from scanning that folder (again
on each **Load**, so added or removed files show up without a restart), and everything shown is decoded from a
file when it is opened. The code holds the format rules and the script command table, as the game's
executable does; a file that breaks those rules shows an error instead of an assumed result.

On Windows the editor renders with DX12. The default wgpu setup also probes OpenGL, which on some drivers
shows a "LoadLibrary failed with error 126" dialog. Set `WGPU_BACKEND` (`dx12`, `vulkan`, `gl`) to choose
another backend.

The 3D views (scenes and models) are drawn on the graphics card with the window's wgpu device (`src/gpu.rs`):
the triangles and textures stay on the card, and a picture is drawn 4× multisampled, with bilinear filtering
and mipmaps, only when the camera or the scene changes. It draws what the CPU renderer (`src/render.rs`) draws,
with the same camera, lighting, highlight and alpha rules; `--render` and the tests use the CPU one, and
`SOA_EDITOR_CPU=1` makes the window use it too. Picking (what is under the pointer) is a ray through the
triangles on the CPU. Output names the adapter at start (`3D views: …`). Measured on the first room
(12,141 triangles): the CPU took 19 ms for a 640×360 picture (about ten times that for a full window),
a pick 0.11 ms; the test `the_card_draws_what_the_cpu_draws` draws that room both ways and compares them
in 8×8 blocks.

## The Project Manager

The editor opens on its projects, as Unity's Hub and Godot's project list do (`src/project_manager.rs`):

- **The list:** the mod projects opened before, most recent first, and every folder of the repository's
  `mods/`; each with its path and what it holds (scripts, new scenes, changed maps, textures). A double
  click, Enter or **Open** opens one. A project whose folder is gone says so and can be taken off the list.
- **New project…** asks for a name and makes `mods/<name>/`. **Open a folder…** opens a project kept
  somewhere else.
- **Setup** says what the editor needs and gives a way to get it. *Game files*: the extracted disc, with
  **Choose the folder…**, and, while none is found, **Extract from a disc image…**, which runs
  `build/tools/dtk disc extract` on your own image (ISO, GCM, RVZ) into `build/disc-extract`. *PC port*:
  needed only for Play; when it is missing the line names the command that builds it. On Windows it also
  says whether Monaco was fetched.

`--project`, `--open`, `--scene` and `--run` go straight to the editor. From the editor,
**Project → Project Manager…** comes back to the list (Back to the editor, or Esc, returns).

## The Export window

**Project → Export…** makes the project into something to run outside the editor. There is one kind for
now, the web: a folder with a page that runs the PC port in a browser, drawn by WebGL2
([port/web/README.md](../../port/web/README.md)). The window chooses:

- **the scenes in the export**: the project's own are ticked the first time, and the filter finds any scene
  of the disc. Only the disc files that the title and those scenes read are copied, so an export of one
  cutscene is some 27 MB of the disc's 1.3 GB;
- **where the game starts**: the main menu, which is the default, or one of the scenes, without logos or
  title;
- **the scene New Game starts in**, in place of the game's first one;
- whether to keep **the demos the title plays** before it shows, which make the export larger;
- **saved games**: with it the title keeps its menu (New Game, Continue); without it, which is how an export
  starts out, START at the title begins a new game, since the browser does not keep the memory card;
- **the destination folder and the folder's name**. A folder that is there is replaced when it is empty or
  an earlier export; a folder with anything else in it is refused.

**Export** saves the unsaved changes and compiles the project, as Play does, then runs
`tools/port/web_export.py` and shows its steps; a scene that goes on to one outside the export is named in
a note. **Export and Run** then serves the folder from this computer and opens it in the browser (a page
cannot load the game from `file:`); **Run in the browser** does that for the export just made. The choices
are kept in the project (`export.json`).

The exporter needs the macOS build of the port (`python3 tools/port/build.py`), which leaves the game
module it packs, and Python. The folder holds the game's code and data: it is for your own use, like the
port.

## The window

The window is laid out as the engines' editors are (Godot's above all), in a dark theme: a bar at the top,
panels in docks around the main screen, and a status bar.

- **The bar at the top:** the menus (File, Project, Edit, Editor, View, Build, Help) at the left; the
  **workspaces** of the main screen in the middle; **💾 Save** (the scene: its script, compiled too, and its
  map), **🔨** Compile (the project's scripts and maps), **▶ Play** and **■** Stop (the PC port in the open
  scene) at the right.
- **Workspaces:** one scene is open at a time, and the main screen shows one part of it:
  **🗺 Scene** (its map), **📜 Script** (its Lua source) or **💬 Dialogs** (its messages). **📦 Models** is
  the model viewer. Ctrl+1 to Ctrl+4 choose them (⌘ on macOS), Ctrl+Tab the next. The tab above the main
  screen names the open scene; ● marks unsaved changes and × closes it. Opening another scene closes the
  one open, after asking about its unsaved changes (Save, Discard, Cancel). There is one script open: the
  scene's.
- **Project → Project Settings…** opens the settings for the current mod. Under **General**, choose a
  window size for Play or enter its width and height. The port centers the original 4:3 picture.
  Under **Input Map → Keyboard**, open a binding and press a key, select one from the list, or choose
  **Unassigned**. Buttons, triggers, the D-pad and both sticks can have their own keys. Escape exits Play.
  Under **Input Map → Gamepad**, assign controller buttons and triggers or swap the main stick and C-stick. **Save** writes `project-settings.json` in the mod folder. The next Play session uses it.
- **Editor → Editor Settings…** controls the interface scale. It is shared across projects on this computer.
- **Hierarchy** (left) shows the open scene: its root, the object kinds and each object's ID. Pick an
  object here or in the Scene to inspect it; a right click gives its actions (Frame, Duplicate, Remove,
  Revert). The **📜** mark beside the scene opens its script, and beside an object its interaction (its event
  block in the script). In the Script workspace, **Objects / Labels** switches to the script's labels; in
  Dialogs the panel lists the dialogues, in Models the file's records.
- **Library** (bottom) catalogs scenes, scripts, models, imported textures and stereo audio. Select a type
  or collection, search, and click column headers to sort. Double-click a scene to open it.
  Right-click a resource to organize it into a collection. The Folders, Scripts and Models views remain available.
- **Inspector** (right) shows what is selected, as an engine's inspector does: a header (ID, kind, whether
  it is as on the disc) and **components** that fold with a click on their bar. For a scene object:
  **Transform**, **Treasure** (a chest), **Materials**, **Interaction** (its script: Edit script, the
  dialogue it shows, the commands that refer to it) and **Details**, folded, with what few need (record,
  triangles, raw values). A value that is not the disc's has an orange bar at its left. The object stays
  in the Inspector in the Script workspace too. With no object selected it shows the scene itself: its
  map, a button to its script and one to its dialogues, and its files, folded. In Dialogs it shows the
  selected message and where the scene uses it.
- **Output** (bottom): what the editor did (saves, compiles, errors) and, while the port runs, what it prints
  (`build/editor-play/run.log`).
- **Problems** (bottom): project scripts that do not compile, and what the decoder found in the listing
  shown; a click opens the place. Its tab counts them.
- **Status bar:** the project and the disc (a click opens the folders), the last
  message, and whether the port runs (the bar turns green).

A right click on a panel's tab moves it to another dock or closes it; the View menu shows it again, and
**Reset layout** puts every panel back. The layout, the project, the open scene and its workspace are kept between runs
(eframe's storage: `%APPDATA%\soa-editor` on Windows). Keys: Ctrl+1…4 the workspaces, F5 Play, Shift+F5 Stop,
Ctrl+S Save, Ctrl+W close the scene, Ctrl+F find, Alt+← back in a listing (Help → Keys and mouse).

## Importing textures

1. Drop PNG files onto the editor or choose **Library → Import PNG…**. Select an imported row for a
   preview of its GameCube RGB5A3 colors and transparency. Images can be up to 1024 × 1024.
2. Open a map, select an object, then choose an imported texture in **Inspector → Material textures**
   or drag its Library row onto a material slot. Each slot belongs to the selected object’s first model.
3. **Save to project** or **Play** builds the map with the imported texture embedded. Other objects that
   share the original model keep their own materials. Choose **Original** in a slot to remove its binding.
4. Edit the original PNG and select **Reimport PNG** in the Library. The preview updates immediately.
   Compile or Play to rebuild maps. The project carries its own PNG copy and stable asset ID under
   `assets/textures/`. If the external source moved, Reimport opens a file picker to locate it.

## The script view

- **Library → Scripts**: every `.sct` in `field/`, and the scripts of the open project. `●` marks a script changed in
  the project, `+` a new one, `⚠` one whose source has no compiled `.sct` or a newer one. A double click opens
  the scene; the right-click menu opens its script or its compiled listing. **➕ Add** asks
  for a name and creates a source with `init` and `loop`.
- **Hierarchy → Labels** (Script workspace): the directory entries with their original names (in the Lua, the `::labels::` of the text).
  `init` runs once when the map loads, `loop` runs again each time it ends, and message blocks are labels
  too (hide them with the check box).
- **Listing** (**📄 Compiled**, at the right of the Script workspace; also View → The script's compiled listing): one line per instruction with its word address. Expressions are infix (`flag[0x13] == 1 &&
  flag[0xb] == 0`). `if` jumps in the compiler's usual shape become `if … { } else { }` blocks. Other
  branches (`goto`, `gosub`, `switch` cases, unstructured `if`) are links: click to follow, **◀ Back** to
  return. `&` in the gutter marks a parallel command (`0x0D` prefix): the main thread starts it and continues
  in the same frame. Messages show the speaker and text under the command. Unreachable words and the name
  pool are summarised in one line each.
- **Inspector** (with the listing shown): the selected instruction's name and where it comes from, and its
  text with control markers; folded under **Details** and **Raw words**, its handler, operand grammar,
  continue flag, tag, whether the main thread waits for it, and its words.

Variables print as `byte[i]`, `flag[i]`, `f[i]` (script floats) and `sys[i]` (system variables). Command
names are original (from the game's diagnostics), keywords, or descriptive `snake_case` names of ours; hover
over a command to see which, with its handler and evidence.

Numbers whose meaning is known print as names, which the Lua text also accepts: `flag_set(EVENT_LOCK)`,
`sys[ARRIVAL] == ARRIVAL_FROM_BATTLE`, `switch(sys[ARRIVAL], {[ARRIVAL_FROM_SAVE] = …})`. A name compiles to
its number, so the script's bytes do not change, and a number still works where a name exists. The names
come from the game source's [include/game/script/scpt_names.h](../../include/game/script/scpt_names.h),
which the C code uses as well; its comment describes the forms of its lines. A name added there appears in
the editor at its next build, with its comment as the tooltip and in the completions.

### The Script workspace and the project

On Windows the text of the Script workspace is **Monaco**, the editor of Visual Studio Code (`src/monaco.rs`,
`web/`): its minimap, find and replace (Ctrl+F, Ctrl+H), command palette (F1), multiple cursors, folding,
bracket pairs and Ctrl+click to a definition, in the editor's colours. Monaco knows no command of the game: it
asks the editor, which answers with the help below (`src/script_help.rs`), so completion, argument hints and
tooltips are the same as in the editor's own text field. Its context menu adds "Show This Object in the
Scene", "Open the Scene's Map" and "Play This Scene"; Ctrl+S, Ctrl+Shift+S, F5, Shift+F5, Ctrl+W and Ctrl+Tab
do what they do in the window. The lines that ran are coloured there too, with marks in the minimap, and a
compile error is underlined on its line. Monaco is a web view (WebView2, part of Windows) placed over the
document: while a menu, a dialog or a floating window of the editor is open it is hidden, so that they show.
Run `python tools/soa-editor/fetch_monaco.py` from the repository root to install Monaco on Windows.
The script verifies the SHA-512 of release 0.52.2 from npm and unpacks it into `build/monaco/`. Without them, on other systems, or with `SOA_EDITOR_TEXT=1`, the tab uses the
editor's own text field, described below. `SOA_MONACO_DEMO=suggest|signature|hover|trace` makes the page show
one of its features by itself (for captures; the text is not saved), `SOA_MONACO_DEBUG=1` prints where the view
is placed and what the page reports.

The arrows beside Lua line numbers collapse and expand event labels, conditionals and multiline calls.

**Editing an actor.** Open a scene and click the **📜** mark of an object in the Hierarchy (or an ID under
**Script interactions**, or **Edit script** in the Inspector's Interaction component), or choose
**Interactions** in the Script workspace and search by ID or dialogue. For example, select actor **3003** in `me002a` to edit
Pow's interaction. The Inspector links to his bark (`M00040000`) under **Dialogue**. Under
**Referenced by**, click a movement command to open the scene sequence that moves him. These links
recognize literal IDs passed to known actor commands. **New interaction…** adds an event for the
specified ID. Placing the corresponding object in the scene is a separate map edit.

**Extract to actor file** saves that event into `scripts/field/me002a.actors/M03003.lua`.
You can rename it to `npcs/Pow.lua` under the same scene's `.actors` folder. Keep the event label
`::M03003::` on the first line. The main scene keeps an anchor at the extraction point so existing
jumps and fall-through still work. You can also add an independent Lua event directly in that folder,
using a fresh five-digit label. Save, Play and `--project-build` assemble the scene, actor sources
and dialogue into one `.sct`. A compile error in an actor source reports its file and line and
keeps the last successful build.

Help while writing:

- **Completion.** Typing a name opens a list of commands, Lua words, variables and the script's labels, each
  with its arguments. Tab or Enter inserts the choice (a command with its parentheses); Esc closes the list.
  It opens only while you type, never when the cursor merely lands on a word.
- **Argument hint.** Inside a command's parentheses, a box above the line shows its signature (from the
  command's operand grammar), which argument the cursor is on, and the start of its description.
- **Tooltips.** The pointer over a command shows its number, handler, where its name comes from, whether it
  waits, and its description. Over a variable or a Lua word it says what that is; over a label, where it is
  defined, and for a message (a label followed by `text(…)`, such as the one `PRINT_MES` or `SELECT` names) who
  says it and its lines, as the message box shows them. Over a number it says what the number is where it
  stands:
  - an object of the scene, when the script has the object's event block `::M0nnnn::`;
  - a progress flag, inside `flag[…]` or `flag_set(…)`;
  - which argument of which command it is.

  For a chest, it also says which treasure entry it is and what it gives: item and amount, or gold. Those come
  from the treasure table and item names of the disc's executable (`sys/main.dol` beside `files/`), read at run
  time. Ctrl+click on a label, or on an object's number, goes to it; in Monaco, F12 does too, and Alt+← (or the
  mouse's back button, or "Go Back" in the context menu) returns to where the jump started, Alt+→ forward
  again. Standalone Monaco has no such history of its own, so the page keeps it (`web/editor.js`).
- **Play (F5)**, in the top bar: starts the PC port straight in the scene shown, with
  `SOAL_SCENE` and the project's `SOAL_SCT_DIR`: no title, no menus. The port runs its boot as fast as it can
  without drawing, so the scene runs about a second after the click (0.8 s for `me101b`, 1.7 s for a new
  scene whose project was compiled first, measured). Unsaved changes are saved first and the project is
  compiled; a disc script that was not changed runs as the disc has it, and nothing is added to the project.
  The port uses a memory card of its own under `build/editor-play/`, so your saves are not touched; its log
  goes there too, and into Output. Stop closes it. Only scenes (`meNNNx`) can be started. The port sets up a
  new game as the title's New Game does, with Vyse in the party (so that the menu, X, opens); nothing else of
  the story (items, flags, other members). When the port crashes, Output says so in red with the error it
  printed; `python tools/port/callers.py build/editor-play/run.log` names its call stack.
- **What runs.** While the scene plays, the Script workspace colours the lines whose instructions have run (yellow)
  and the line the script's main thread ran last (green): the command it waits on, for one. "Follow the
  running line" keeps that line in view. The port writes the trace ten times a second
  (`SOAL_SCT_TRACE`, `build/editor-play/trace.bin`). The editor compiles the text shown to learn which line
  each instruction comes from (`lua_compile::compile_lines`, `lua::assemble_lines`). It shows nothing while
  the text has unsaved changes, since those lines may no longer be the ones that run. Deferred and parallel
  commands count as run; only the main thread has a green line. A bar above the code says whether the port
  runs ("▶ running in the PC port", how many lines ran, the line it is on) or how its last run ended
  ("■ last run: the port closed", or crashed at a retrace); the yellow lines stay after it ends, the green
  one does not. Clear forgets what ran so far: from then on, only what runs again is coloured.
- **Find (Ctrl+F).** A bar above the code: matches ignore case and are all marked, the current one
  brighter. Enter or F3 goes to the next, Shift+Enter or Shift+F3 to the previous, Esc closes the bar.

The **📜 Script** workspace shows the script as Lua source with line numbers and colours: the project's source, else the
disc's script decompiled. **Save and compile** (Ctrl+S) writes the source into the project and compiles it;
when it does not compile, the source is saved anyway, the error names its line (**show line N** puts the
cursor there) and the last `.sct` that compiled stays. **↺ Restore from the disc…** (in the tab's header,
and in the Scripts view’s right-click menu) puts the disc's version back: a dialog says what goes (the project's
source and compiled script, the unsaved changes) and asks first. For a new script the button is **🗑 Delete
script…**, through the same dialog. Closing a script with unsaved changes asks whether to save or discard them
first.

**Editing dialogues.** In the **💬 Dialogs** workspace, choose a dialogue or search the whole scene by ID, speaker,
dialogue name or words. For example, in `me002a` search for `M00040000` to open Pow's conversation.
The editor groups familiar ID patterns such as `M0004|0000`, `MQ016|0000` and `Ms013a|000`.
Custom labels are listed under **Other messages**. You can give a group a project-local name
with **Edit dialogue…**. **Speaker** and **Message** update the game preview. **Advanced** exposes
the full game text, control codes, message ID and skip header.

- **New dialogue…** creates a named group and its first message. **New message** and **Duplicate**
  allocate an unused ID in the selected group.
- **Add reply here**, next to a standalone `PRINT_MES` reference, creates a message and inserts its
  call at that specific point in the scene. **Copy Lua call** lets you place a message elsewhere.
- **Delete message…** or **Edit dialogue… → Delete dialogue…** shows the affected script references.
  Redirect them to a surviving message or remove the standalone print calls, then confirm.
- **Save and compile** writes the records and optional group names to `scripts/field/<scene>.texts.json`
  and builds the scene's SCT. Open a legacy script and choose **Import messages from scene Lua** to
  bring inline blocks into this view. Monaco's Ctrl+click on a message ID and links in the Actors
  Inspector open the corresponding message. `--open NAME --texts` opens that workspace directly.

A message is data the code points at, not a command that shows it: `PRINT_MES(name, default2)` shows the
message block that starts at `::name::` (a name of up to 16 bytes, not starting with `_`), whose next line
is `text(…)`. Put new messages where the script does not run into them, after a `stop()` or a `goto`, like
the disc's. The compiler refuses a `text(…)` anywhere else, inside an `if` or after a command, with the line
and this advice: the game would run its letters as instructions.

A project is a folder, chosen with `--project` or File → Disc and project folders… (default `mods/main`):

```text
<project>/scripts/field/<name>.lua   the source of each changed or new script
<project>/build/field/<name>.sct     compiled on every save
```

The PC port loads the compiled scripts with `SOAL_SCT_DIR=<project>/build` (shown in Inspector). A
project made from the disc's scripts holds the game's text: keep it under the ignored `mods/`, or anywhere
outside the repository. `tools/port/tests/lua_intro.py` follows this workflow without the window. It changes
the first message of a new game and the start of its opening in `me201a`, builds the project, and checks in
the port's frames and log that the game shows the new line and starts the opening later.

For Dolphin, `--project-disc DIR --image DISC.iso [--disc-out FILE]` compiles the project and copies an
uncompressed image of the disc (ISO or GCM; convert an `.rvz` with Dolphin's `DolphinTool convert -f iso`).
Each changed script goes into the free space after the disc's last file, and its entry in the file table
points at it. Nothing else in the image changes. A new script is left out: the disc can carry only changed
scripts for now. The copy holds the game, so it stays out of the repository like the project.
`tests/dolphin_intro.py` makes such a disc with the same two edits, runs it and the original in Dolphin with
the same input, and checks that only the message box differs and the opening starts 60 frames later.

**New scenes.** The game loads `field/meNNNx.sct` and the map `field/aNNNx.mld` for scene `meNNNx`, with NNN
from 000 to 599. A new scene therefore needs a map under its own name. The project's `scenes.txt` gives it the
map of an existing scene, one pair a line:

```text
# new scene, then the scene whose map it uses
me201z me201a
```

"New script…" asks for that scene when the name is a scene's, and the Script workspace shows it. The build writes
`build/aliases.txt` (`field/a201z.mld field/a201a.mld`): the PC port serves the existing map under the new
name from it. `--project-disc` adds the new script and an entry for the map, pointing at the existing map's
data, to the disc's file table. Another script reaches the scene with `map_change("me201z.sct")`. Pick a
part letter that the number does not use yet (`me201z`): data tables indexed by the scene's number then stay
valid. `tests/dolphin_intro.py` and `tools/port/tests/lua_intro.py` run such a scene.

## The scene view

A **scene** document draws a scene's map (`field/aNNNx.mld` for scene `meNNNx`) with every object where the
game places it. It reads each map record's id, kind, position, rotation and scale.

- **The Hierarchy:** the objects by id and kind, with a filter. Objects without a model, such as trigger zones
  (`goscript`), are grey and are not drawn; changed ones orange, new ones green.
- Select an object in the viewport, Hierarchy or from its ID in Lua. The Hierarchy reveals its row.
  **F** or **Frame (F)** centers the view on the object's bounds. **Isolate** hides the surroundings;
  click it again to return to the previous camera. Objects without geometry have a position marker.
- **Edit → Undo / Redo** restores individual scene edits, including material assignments, transforms,
  treasure entries, duplication and removal. A drag is one edit. Use **⌘Z / ⇧⌘Z** on macOS or
  **Ctrl+Z / Ctrl+Shift+Z** on other platforms with the scene active. The history stays available
  after saving and starts fresh when opening another map.
- **Inspector:** the Transform component has position, rotation and scale (X, Y, Z fields); a chest has a
  Treasure component with its entry and its contents; record, triangles, the chest's flag and the raw values
  are under Details.
- **To its script:** "Edit script" in the Interaction component (or the object's 📜 mark in the Hierarchy)
  opens the object's event block `::M0nnnn::` by itself in the Script workspace.
- **The camera:** drag to turn, right-drag to move, wheel to zoom; "Frame all" shows the map from above,
  framed on what is not a backdrop. **[I]** A backdrop is a `walluv` record (a sky or a sea around the whole
  map, so read from its name and size) or any record more than 2000 units across; it is drawn only while the
  camera is inside it, since seen from outside it hides the whole map.
- **Moving objects:** the selected object's position, rotation (degrees) and scale are number fields, and
  Ctrl+drag in the picture moves it along the floor. A changed object is marked ● in the list and in its
  fields; "Revert" undoes it.
- **Adding objects:** "Duplicate" makes a new object, a copy of the selected one with the next free id,
  set a little aside. It is marked + in the list and can be removed. For a chest the treasure entry is a
  field, and Inspector says when another chest has the same entry, since they then share its "opened"
  flag. "Copy the interaction of N" (Interaction component) copies the template's `::M0nnnn::` block for the new id into
  the scene's script, which is saved into the project: the new number, internal labels renamed, and a
  chest's flag changed to the new entry's.
- **Saving:** Save (the top bar, Ctrl+S) keeps only what changed, one line each, in `<project>/maps/a101b.txt`
  (`4114 copy 4113`, `4114 position -90 16 -125`, `4114 value 8 36`). The build (Play, `--project-build` with `--root`, `--project-disc`)
  applies it to the disc's map and writes `<project>/build/field/a101b.mld`, which the PC port reads through
  `SOAL_SCT_DIR`. ▶ Play saves, then starts the scene.
  Changing a map a new scene borrows changes it for
  the scene it comes from too.

To get here from a script:

- **🗺 Scene** in the top bar shows the map of the open scene;
- right-click on an object's number or on its `::M0nnnn::` label, then "Show object N in the scene";
- from the command line, `--scene me101b --object 4113`.

A new scene shows the map of the scene it names in `scenes.txt`.

## The model view

- **Library → Models**: every `.mld` under `files/`. A file opens on its first record with a model.
- **Records, Models, Motions** (Hierarchy → File): an MLD holds records (named after their object callback, such as
  `objPlayerAct`), each with model blocks and motions. Motions that do not fit the selected model are grey;
  NSSM and NCAM motions are listed but not played yet.
- **Viewport**: drag to orbit, right-drag to pan, wheel to zoom; **Play/Pause**, frame slider and speed for
  the motion; textures and lighting can be switched off. **skeleton** draws the object hierarchy over the
  model: a line from each object's origin to its parent's. Click the model to select the object under the
  pointer the pointer (the background clears the selection); the bottom left names the object under the pointer. It
  is drawn on the graphics card (`src/gpu.rs`; the CPU rasterizer `src/render.rs` without one): a preview,
  not an emulation of the GameCube's TEV.
- **Objects** (Hierarchy → Objects): the model's object tree in walk order (`#n`, its model if it has one, its
  eval flags), foldable; grey objects are hidden (flag 8) or not reached by the walk. The selected object is
  tinted in the viewport and the rest dimmed. **What it moves** tints the vertices the object positions,
  weighted by its share of each skinned vertex; **what it draws** tints the triangles its own polygon
  chunks draw. In skinned models the two differ: an object can move vertices that another object's chunks
  draw. Clicking picks by the same choice (the object that moves the vertex most, or the one that drew it).
  A click on the selected row clears the selection.
- **Inspector**, an object selected: its components. **Object** (parent, first child and next sibling as
  links, motion record), **Transform** (position, angles or quaternion, scale, its origin in the current
  pose) and **Model N** (bounding sphere, triangles drawn); folded, **Eval flags** with their meaning,
  **Vertex chunks** (kind, count, buffer entries, weights) and **Polygon chunks** (textures with wrap modes,
  material colours, strips, blend and cache chunks).
- **Inspector**, no object selected: the model. **Model** (object, triangle and motion-record counts) and
  **Textures** (the list with sizes, or "not in this file"); folded, **Details** (file, record, block offset
  and size) and **Raw record**, the record's 0x68 bytes word by word with the known fields labelled,
  including model and motion lists, offsets and the name.

`--objects FILE [--record N] [--model N]` prints the object tree as text, and `--render` takes `--node N`
(highlight what object N moves; add `--drawn` for what it draws) and `--skeleton`, so the same views work
without a window.

**Export FBX** (viewport toolbar) writes the selected model to
`extracted/assets-output/fbx/FILE_rRECORD_mMODEL.fbx` and says where.

## FBX export

One binary FBX 7.4 file per model holds what an engine or a 3D tool needs to use it:

- **Skeleton**: one bone per object (`obj_000`, ...), with the object's position, rotation (in its own order,
  XYZ or ZXY) and scale, under a root named after the file, record and model.
- **Mesh**: one mesh with every triangle the model draws, with normals, UVs, vertex colours when the model
  has them, and a material per texture and colour combination. Textures are embedded as PNG.
- **Skin**: each vertex is weighted to the objects whose vertex chunks wrote it. The bind pose is the pose
  without motion, except where vertices shared by several objects do not meet there (some battle models were
  bound in another pose): those objects' bind matrices are recovered from the shared vertices.
- **Motions**: every NMDM motion of the record that fits the model becomes an animation stack named as in the
  motion list (`motion_05`), baked at every frame at 30 frames per second. Shape and camera motions are left
  out.

The same file comes from `--fbx FILE.mld [--record N] [--model N] [--motion N] [--out NAME.fbx]`, which also
prints counts and the skinning check below.

To check an export in Blender (the importer runs on its own code, not ours):

```powershell
cargo run --release -- --fbx player.mld --reference 0,10,20
blender -b --factory-startup --python tests/blender_fbx.py -- ../../extracted/assets-output/fbx/player_r0_m0.fbx ../../extracted/assets-output/fbx/player_r0_m0.reference.json
```

`--reference` writes the game walk's position of every vertex at those frames of the first motion;
`tests/blender_fbx.py` imports the FBX, plays that motion and compares Blender's skinned mesh with it.

## Checks

`--check` must report the same totals as the Python decoder
(`python -m tools.assets.explorer --root extracted/GEAE8P scripts`): on the US disc, 258 files, 479,218
instructions and no problems. The two decoders implement the same rules; change both together.

`--models-check` decodes every MLD: on the US disc, 1,791 files, 16,572 model blocks (6,201 distinct by
content; map files carry their own copies), 87,048 resolved texture references, 23,798 motions posed, and no
problems.

`--fbx-check` exports every model of every record with its motions in memory (about 4 minutes), reads each
file back and measures the skinning against the game's walk at three frames of every motion: on the US disc,
30,493 models and 27,243 motions, every file reads back, and 47 models have an error over 1e-3 of their radius
(at most 3.3% of the radius).

`--lua-check` decompiles every script to Lua text (`src/sct/lua.rs`), reads the text back
(`src/sct/lua_compile.rs`) and assembles it. On the US disc, all 258 files come back byte for byte. Of
469,517 instructions (a deferred instruction counts with its `defer`), 469,241 are readable and 276 stay raw
words; 13,951 of 15,680 `if`s become blocks. Each instruction is encoded again while it is decompiled, so a
raw word only means the text form cannot spell it yet. Its edit test inserts two lines in every text, at the
start and in the middle, compiles and decompiles: all 258 come out unchanged but for those lines. The `.lua`
files written with `--lua-out` and the SCTs written with `--lua-compile` hold the game's text: they go under
the ignored `extracted/assets-output/` and must never be committed.

## Layout

| File | Content |
|---|---|
| `src/main.rs` | command line |
| `src/app.rs` | the window: the top bar (menus, workspaces, Save and Play), docks, the main screen, status bar; the open scene; Library, Output, Problems |
| `src/inspector.rs` | the Inspector's look: header, folding components, rows of a label and its value |
| `src/project_manager.rs` | the Project Manager the editor opens on: the projects, a new one, what the editor needs |
| `src/workspace.rs` | the docks and their panels: moving, closing, showing again, the tabs |
| `src/theme.rs` | the dark theme, fonts and text sizes |
| `assets/icon.png` | the editor's icon, for its window and the Dock (`app.rs`, `icon`) |
| `src/models_view.rs` | a model file: records and object tree (Hierarchy), viewport, Inspector |
| `src/models_cli.rs` | `--models-check`, `--objects`, `--render`, `--fbx` and `--fbx-check` |
| `src/fbx.rs` | the binary FBX writer (and a reader for its own files) |
| `src/fbx_export.rs` | the FBX export: skeleton, skinned mesh, materials, baked motions, the skinning check |
| `tests/blender_fbx.py` | imports an export in Blender and compares it with the game's vertex positions |
| `src/paths.rs` | finding the extracted disc, loading files, the output folder |
| `src/aklz.rs` | AKLZ decompression |
| `src/gvr.rs` | GVR textures |
| `src/ninja/` | MLD containers (`mld.rs`), chunk models (`njcm.rs`), motions (`motion.rs`), posing and skinning (`pose.rs`) |
| `src/scene.rs` | an opened MLD with textures resolved by name |
| `src/render.rs` | the CPU rasterizer, with the per-pixel object buffer, highlight and skeleton; the camera's matrix and the picking ray |
| `src/gpu.rs` | the 3D views on the graphics card (wgpu): meshes, textures with mipmaps, the multisampled picture egui shows |
| `src/sct/mod.rs` | SCT parsing, instruction decoding, whole-file walk |
| `src/sct/ops.rs` | the 266-entry command table |
| `src/sct/text.rs` | message text: 0x7F spaces, Shift-JIS, `\h(…)` speaker, `\n` |
| `src/sct/view.rs` | the readable listing shared by the window and `--dump` |
| `src/sct/lua.rs` | scripts as Lua source: decompiler, assembler, Lua text (`--lua`, `--lua-check`) |
| `src/sct/lua_compile.rs` | reading that Lua text back into a document (`--lua-compile`) |
| `src/project.rs` | a mod project: sources, compiled scripts, the library (`--project`, `--project-build`) |
| `src/script_edit.rs` | the Script workspace's text: source editor, colours, save and compile |
| `src/disc.rs` | a copy of a disc image with some files replaced (`--project-disc`) |
| `src/monaco.rs`, `web/` | the script's text on Windows: Monaco in a WebView2 view, the page and its messages; `fetch_monaco.py` gets Monaco |
| `src/script_help.rs` | the script's help: completions, signatures, tooltips, what numbers stand for |
| `src/dol.rs` | the disc's executable, read for the treasure table and item names |
| `src/scene_view.rs` | a scene's map: objects drawn in place, listed (Hierarchy), inspected, moved, duplicated (Inspector) |
| `src/map_file.rs` | changing a map file: record fields, values, new records copied from others |
| `src/play.rs` | starting the PC port in a scene (Play, `--play`, `--run`), reading its trace |
