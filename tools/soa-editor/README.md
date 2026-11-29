# Skies of Arcadia Legends editor

A native Rust application (egui) for looking at the game's data the way an engine editor would. It opens
three kinds of document:

- **Scripts** shows each field script (`field/*.sct`) as a readable listing or as Lua source.
  You can edit, save and compile the Lua into a mod project.
- **Scenes**: a scene's map with every object where the game places it; objects can be moved and added.
- **Models** previews textured models and their animations from MLD files and exports them to FBX.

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
cargo run --release                                  # opens the editor
cargo run --release -- --open me002a.sct --goto 11051  # a script, scrolled to a word address
cargo run --release -- --open me201a.sct --edit      # a script's Lua source (in the default project)
cargo run --release -- --project mods/intro          # another mod project
cargo run --release -- --project-build mods/main     # compile every script of a project; exit 1 on errors
cargo run --release -- --play me201a                 # compile the project, start the PC port in that scene
cargo run --release -- --open me201a.sct --run       # open its Lua and press Play
cargo run --release -- --scene me101b --object 4113  # that scene's map, object selected
cargo run --release -- --open me101b.sct --edit --split side  # its Lua and, beside it, its map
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

By default the disc is looked up in `extracted/` two levels above this folder (the repository's), then in
`extracted/` beside the working directory. `--root` takes `extracted/`, `extracted/GEAE8P` or its `files/`
folder, and so does File → Disc and project folders… in the window.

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

## The window

The window is laid out as the big engines' editors are, in a dark theme: a menu bar (File, Edit, View, Build,
Help), a toolbar, panels in docks around the open documents, and a status bar.

- **Toolbar:** Save and Save all; Compile (the project's scripts and maps); 🗺 Map, the map of the scene shown;
  the two split buttons (side by side, one above the other; again: one pane); ▶ Play and ■ Stop, the PC port
  in that scene.
- **Content** (left): the disc's and the project's scripts, or the disc's model files, with a search field
  and ➕ Add (a new script). A click opens a script in the preview tab (in italics), which the next click
  reuses; a double click opens its Lua in a tab of its own. Right-click: open the Lua, the listing or the
  map, or play.
- **Outliner** (upper right): what the document holds: a script's labels, a scene's objects, a model file's
  records, models and motions. A click goes there.
- **Details** (lower right): what is selected: the instruction of a listing, a script's files and scene, a
  scene's object, a model's object tree and parts.
- **Output** (bottom): what the editor did (saves, compiles, errors) and, while the port runs, what it prints
  (`build/editor-play/run.log`).
- **Problems** (bottom): project scripts that do not compile, and what the decoder found in the listing
  shown; a click opens the place. Its tab counts them.
- **Documents** (centre): a tab each. ● marks unsaved changes; closing one, or the window, asks first.
  Middle-click or × closes a tab; right-click closes the others. Split in two panes, scripts go to the first
  (left, or above) and the scene and the model file to the second, and the map of the script shown is loaded
  there by itself (View → Show the map of the script shown beside it; not while the map open has unsaved
  changes). A blue line marks the pane in front: the one the toolbar, the Outliner and Details speak of; a
  click in a pane brings it to the front. View chooses the split too, and `--split side|stacked|none`.
- **Status bar:** the project and the disc (a click opens the folders), the listing's sizes, the last
  message, and whether the port runs (the bar turns green).

A right click on a panel's tab moves it to another dock or closes it; the View menu shows it again, and
**Reset layout** puts every panel back. The layout, the split, the project and the open documents are kept between runs
(eframe's storage: `%APPDATA%\soa-editor` on Windows). Keys: F5 Play, Shift+F5 Stop, Ctrl+S Save,
Ctrl+Shift+S Save all, Ctrl+W close, Ctrl+Tab next document, Ctrl+F find, Alt+← back in a listing
(Help → Keys and mouse).

## The script view

- **Content**: every `.sct` in `field/`, and the scripts of the open project. `●` marks a script changed in
  the project, `+` a new one, `⚠` one whose source has no compiled `.sct` or a newer one. A click shows the
  listing (of the project's compiled `.sct` when there is one); a double click opens the Lua. **➕ Add** asks
  for a name and creates a source with `init` and `loop`.
- **Outliner**: the directory entries with their original names (in the Lua, the `::labels::` of the text).
  `init` runs once when the map loads, `loop` runs again each time it ends, and message blocks are labels
  too (hide them with the check box).
- **Listing**: one line per instruction with its word address. Expressions are infix (`flag[0x13] == 1 &&
  flag[0xb] == 0`). `if` jumps in the compiler's usual shape become `if … { } else { }` blocks. Other
  branches (`goto`, `gosub`, `switch` cases, unstructured `if`) are links: click to follow, **◀ Back** to
  return. `&` in the gutter marks a parallel command (`0x0D` prefix): the main thread starts it and continues
  in the same frame. Messages show the speaker and text under the command. Unreachable words and the name
  pool are summarised in one line each.
- **Details**: the selected instruction's name and where it comes from, handler, operand grammar,
  continue flag, tag, whether the main thread waits for it, evidence, full text with control markers, and raw
  words.

Variables print as `byte[i]`, `flag[i]`, `f[i]` (script floats) and `sys[i]` (system variables). Command
names are original (from the game's diagnostics), keywords, or descriptive `snake_case` names of ours; hover
over a command to see which, with its handler and evidence.

### The Lua tab and the project

On Windows the text of the Lua tab is **Monaco**, the editor of Visual Studio Code (`src/monaco.rs`,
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
- **Play (F5)**, in the toolbar: starts the PC port straight in the scene shown, with
  `SOAL_SCENE` and the project's `SOAL_SCT_DIR`: no title, no menus. The port runs its boot as fast as it can
  without drawing, so the scene runs about a second after the click (0.8 s for `me101b`, 1.7 s for a new
  scene whose project was compiled first, measured). Unsaved changes are saved first and the project is
  compiled; a disc script that was not changed runs as the disc has it, and nothing is added to the project.
  The port uses a memory card of its own under `build/editor-play/`, so your saves are not touched; its log
  goes there too, and into Output. Stop closes it. Only scenes (`meNNNx`) can be started. The port sets up a
  new game as the title's New Game does, with Vyse in the party (so that the menu, X, opens); nothing else of
  the story (items, flags, other members). When the port crashes, Output says so in red with the error it
  printed; `python tools/port/callers.py build/editor-play/run.log` names its call stack.
- **What runs.** While the scene plays, the Lua tab colours the lines whose instructions have run (yellow)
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

The **Lua** tab shows a script as Lua source with line numbers and colours: the project's source, else the
disc's script decompiled. **Save and compile** (Ctrl+S) writes the source into the project and compiles it;
when it does not compile, the source is saved anyway, the error names its line (**show line N** puts the
cursor there) and the last `.sct` that compiled stays. **↺ Restore from the disc…** (in the tab's header,
and in Content's right-click menu) puts the disc's version back: a dialog says what goes (the project's
source and compiled script, the unsaved changes) and asks first. For a new script the button is **🗑 Delete
script…**, through the same dialog. Closing a script with unsaved changes asks whether to save or discard them
first.

**Messages apart.** A script's messages are kept out of its Lua text, in a file of their own beside it,
`<project>/scripts/field/<name>.texts.json`: one record per message block, its id (the label `PRINT_MES` and
`SELECT` name), its text as the Lua form writes it, its `skip` header when it is not `1`, and the label of the
code it stood before (`src/sct/messages.rs`). The **💬 Texts** tab of a script shows them as a list (id, who
speaks, the start of the text; a filter) and the one selected: its id (Rename changes the script's references
too), its text, how the game's box shows it, the lines that show it (a click goes there in the Lua), where it
is compiled in, Duplicate and Delete. **➕ New message** adds one after the selected with the next id
(`M04170016` → `M04170017`) and its speaker. Saving writes both files; compiling merges them back, each block
before the label it stood before (a new one at the end), so that a script nobody changed compiles to the bytes
it came from: `--lua-check` takes all 258 scripts apart and back, 258 of 258 byte for byte, 25,238 blocks
apart and 109 left in the Lua text (those with no label of the code after them). A script of the disc opens
apart; a project source saved before keeps its messages in its Lua text and compiles as it is, and its Texts
tab offers **⇥ Move the Lua text's messages here**, which takes them out by their lines and leaves the rest of
the text (comments, spacing) as written. In Monaco a message's name shows its text on hover, completes, and
Ctrl+click opens it in the Texts tab. `--open NAME --texts` opens a script on that tab.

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

The PC port loads the compiled scripts with `SOAL_SCT_DIR=<project>/build` (shown in Details). A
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

"New script…" asks for that scene when the name is a scene's, and the Lua tab shows it. The build writes
`build/aliases.txt` (`field/a201z.mld field/a201a.mld`): the PC port serves the existing map under the new
name from it. `--project-disc` adds the new script and an entry for the map, pointing at the existing map's
data, to the disc's file table. Another script reaches the scene with `map_change("me201z.sct")`. Pick a
part letter that the number does not use yet (`me201z`): data tables indexed by the scene's number then stay
valid. `tests/dolphin_intro.py` and `tools/port/tests/lua_intro.py` run such a scene.

## The scene view

A **scene** document draws a scene's map (`field/aNNNx.mld` for scene `meNNNx`) with every object where the
game places it. It reads each map record's id, kind, position, rotation and scale.

- **The Outliner:** the objects by id and kind, with a filter. Objects without a model, such as trigger zones
  (`goscript`), are grey and are not drawn; changed ones orange, new ones green.
- **Selecting:** a click in the picture or the Outliner highlights the object and turns the camera to it.
- **Details:** position, rotation and scale (X, Y, Z fields), record, triangles and the raw values. For a
  chest it also gives the treasure entry, its flag and its contents.
- **Back to the script:** "Open its block ::M0nnnn::" opens the scene's script at the object's event block.
- **The camera:** drag to turn, right-drag to move, wheel to zoom; "Frame all" shows the map from above,
  framed on what is not a backdrop. **[I]** A backdrop is a `walluv` record (a sky or a sea around the whole
  map, so read from its name and size) or any record more than 2000 units across; it is drawn only while the
  camera is inside it, since seen from outside it hides the whole map.
- **Moving objects:** the selected object's position, rotation (degrees) and scale are number fields, and
  Ctrl+drag in the picture moves it along the floor. A changed object is marked ● in the list and in its
  fields; "Revert" undoes it.
- **Adding objects:** "Duplicate" makes a new object, a copy of the selected one with the next free id,
  set a little aside. It is marked + in the list and can be removed. For a chest the treasure entry is a
  field, and Details says when another chest has the same entry, since they then share its "opened"
  flag. "Add its event block to the script" copies the template's `::M0nnnn::` block for the new id into
  the scene's script, which is saved into the project: the new number, internal labels renamed, and a
  chest's flag changed to the new entry's.
- **Saving:** "Save to project" keeps only what changed, one line each, in `<project>/maps/a101b.txt`
  (`4114 copy 4113`, `4114 position -90 16 -125`, `4114 value 8 36`). The build (Play, `--project-build` with `--root`, `--project-disc`)
  applies it to the disc's map and writes `<project>/build/field/a101b.mld`, which the PC port reads through
  `SOAL_SCT_DIR`. "▶ Play" saves, then starts the scene; so does the toolbar's, and Ctrl+S saves too.
  Changing a map a new scene borrows changes it for
  the scene it comes from too.

To get here from a script:

- the toolbar's **🗺 Map** opens the map of the script shown, in the Listing or the Lua view (so does
  Details, and the right-click menu of Content);
- right-click on an object's number or on its `::M0nnnn::` label, then "Show object N in the scene";
- from the command line, `--scene me101b --object 4113`.

A new scene shows the map of the scene it names in `scenes.txt`.

## The model view

- **Content → 🧊 Models**: every `.mld` under `files/`. A file opens on its first record with a model.
- **Records, Models, Motions** (Outliner): an MLD holds records (named after their object callback, such as
  `objPlayerAct`), each with model blocks and motions. Motions that do not fit the selected model are grey;
  NSSM and NCAM motions are listed but not played yet.
- **Viewport**: drag to orbit, right-drag to pan, wheel to zoom; **Play/Pause**, frame slider and speed for
  the motion; textures and lighting can be switched off. **skeleton** draws the object hierarchy over the
  model: a line from each object's origin to its parent's. Click the model to select the object under the
  pointer the pointer (the background clears the selection); the bottom left names the object under the pointer. It
  is drawn on the graphics card (`src/gpu.rs`; the CPU rasterizer `src/render.rs` without one): a preview,
  not an emulation of the GameCube's TEV.
- **Objects** (Details, first tab): the model's object tree in walk order (`#n`, its model if it has one, its
  eval flags), foldable; grey objects are hidden (flag 8) or not reached by the walk. The selected object is
  tinted in the viewport and the rest dimmed. **What it moves** tints the vertices the object positions,
  weighted by its share of each skinned vertex; **what it draws** tints the triangles its own polygon
  chunks draw. In skinned models the two differ: an object can move vertices that another object's chunks
  draw. Clicking picks by the same choice (the object that moves the vertex most, or the one that drew it).
  Below the tree, the inspector shows the object: parent, children and siblings as links, eval flags with
  their meaning, motion record, position, angles (or quaternion) and scale, its origin in the current pose,
  and its model: bounding sphere, triangles drawn, each vertex chunk (kind, count, buffer entries, weights)
  and each polygon chunk (textures with wrap modes, material colours, strips, blend and cache chunks).
- **Model** (second tab): block offset and size, object, triangle and motion-record counts, and the texture
  list with sizes (or "not in this file").
- **Record** (third tab) displays the record's 0x68 bytes word by word and labels known fields,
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
| `src/app.rs` | the window: menus, toolbar, docks, documents in one pane or two, status bar; Content, Output, Problems; scripts |
| `src/workspace.rs` | the docks and their panels: moving, closing, showing again, the tabs |
| `src/theme.rs` | the dark theme, fonts and text sizes |
| `src/models_view.rs` | a model file: records (Outliner), viewport, object tree and inspector (Details) |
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
| `src/script_edit.rs` | the Lua tab: source editor, colours, save and compile |
| `src/disc.rs` | a copy of a disc image with some files replaced (`--project-disc`) |
| `src/monaco.rs`, `web/` | the Lua tab's text on Windows: Monaco in a WebView2 view, the page and its messages; `fetch_monaco.py` gets Monaco |
| `src/script_help.rs` | the Lua tab's help: completions, signatures, tooltips, what numbers stand for |
| `src/dol.rs` | the disc's executable, read for the treasure table and item names |
| `src/scene_view.rs` | a scene's map: objects drawn in place, listed (Outliner), inspected, moved, duplicated (Details) |
| `src/map_file.rs` | changing a map file: record fields, values, new records copied from others |
| `src/play.rs` | starting the PC port in a scene (Play, `--play`, `--run`), reading its trace |
