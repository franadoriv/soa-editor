# Skies of Arcadia Legends editor

A native Rust application (egui) for looking at the game's data the way an engine editor would. It has two
modes, chosen at the top left:

- **Scripts**: a read-only viewer for the field scripts (`field/*.sct`); format in
  [docs/scripts.md](../../docs/scripts.md).
- **Models**: a model explorer for the MLD files: models with their textures, posed and animated with their
  motions, and exported to FBX; format in [docs/models.md](../../docs/models.md).

The editor reads an extracted disc at run time and shows its contents, dialogue and models included, on screen.
It never writes game content into the repository; `--render` and the FBX export write
under the ignored `extracted/assets-output/`.

## Build and run

From the repository root, in any shell (Windows PowerShell 5.1 has no `&&`):

```powershell
.\make run editor                                    # Windows (make.cmd); `make run editor` elsewhere
cargo run --release --manifest-path tools/soa-editor/Cargo.toml   # the same, without the shortcut
```

`make test editor` runs the unit tests and `make check editor` the two whole-disc checks below.

Or from this folder:

```powershell
cd tools/soa-editor
cargo run --release                                  # opens the editor
cargo run --release -- --open me002a.sct --goto 11051  # a script, scrolled to a word address
cargo run --release -- --open player.mld             # the Models mode with a file open
cargo run --release -- --check                       # decode every script; totals; exit 1 on problems
cargo run --release -- --dump me002a.sct             # the readable listing as text, for terminals and scripts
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
folder, and the path field at the top of the window does the same.

The editor keeps no index or copy of the disc's contents: the file lists come from scanning that folder (again
on each **Load**, so added or removed files show up without a restart), and everything shown is decoded from a
file when it is opened. The code holds the format rules and the script command table, as the game's
executable does; a file that breaks those rules shows an error instead of an assumed result.

On Windows the editor renders with DX12. The default wgpu setup also probes OpenGL, which on some drivers
shows a "LoadLibrary failed with error 126" dialog. Set `WGPU_BACKEND` (`dx12`, `vulkan`, `gl`) to choose
another backend.

## The script view

- **Scripts** (left): every `.sct` in `field/`.
- **Labels**: the directory entries with their original names. `init` runs once when the map loads, `loop`
  runs again each time it ends, and message blocks are labels too (hide them with the check box).
- **Listing**: one line per instruction with its word address. Expressions are infix (`flag[0x13] == 1 &&
  flag[0xb] == 0`). `if` jumps in the compiler's usual shape become `if … { } else { }` blocks. Other
  branches (`goto`, `gosub`, `switch` cases, unstructured `if`) are links: click to follow, **◀ Back** to
  return. `&` in the gutter marks a parallel command (`0x0D` prefix): the main thread starts it and continues
  in the same frame. Messages show the speaker and text under the command. Unreachable words and the name
  pool are summarised in one line each.
- **Inspector** (right): the selected instruction's name and where it comes from, handler, operand grammar,
  continue flag, tag, whether the main thread waits for it, evidence, full text with control markers, and raw
  words.

Variables print as `byte[i]`, `flag[i]`, `f[i]` (script floats) and `sys[i]` (system variables). Command
names are original (from the game's diagnostics), keywords, or descriptive `snake_case` names of ours; hover
over a command to see which, with its handler and evidence.

## The model view

- **Model files** (left): every `.mld` under `files/`.
- **Records, Models, Motions**: an MLD holds records (named after their object callback, such as
  `objPlayerAct`), each with model blocks and motions. Motions that do not fit the selected model are grey;
  NSSM and NCAM motions are listed but not played yet.
- **Viewport**: drag to orbit, right-drag to pan, wheel to zoom; **Play/Pause**, frame slider and speed for
  the motion; textures and lighting can be switched off. **skeleton** draws the object hierarchy over the
  model: a line from each object's origin to its parent's. Click the model to select the object under the
  pointer (the background clears the selection); the bottom left names the object under the pointer. Rendering is a CPU rasterizer (`src/render.rs`): a preview, not an
  emulation of the GameCube's TEV.
- **Objects** (right, first tab): the model's object tree in walk order (`#n`, its model if it has one, its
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
- **Record** (third tab): the record's 0x68 bytes word by word, labelled with what
  [docs/formats.md](../../docs/formats.md#mld-and-nmld) knows (model and motion lists, offsets, name) and
  marked unknown elsewhere.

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
prints counts and the skinning check below. How the export maps the game's data, and what it cannot carry,
is in [docs/models.md](../../docs/models.md#fbx-export).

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
problems ([docs/models.md](../../docs/models.md#corpus-check)).

`--fbx-check` exports every model of every record with its motions in memory (about 4 minutes), reads each
file back and measures the skinning against the game's walk at three frames of every motion: on the US disc,
30,493 models and 27,243 motions, every file reads back, and 47 models have an error over 1e-3 of their radius
(at most 3.3%; [why](../../docs/models.md#fbx-export)). `make check editor` runs the three checks and, when
Blender is installed, the Blender comparison above.

## Layout

| File | Content |
|---|---|
| `src/main.rs` | command line |
| `src/app.rs` | the window and the Scripts mode |
| `src/models_view.rs` | the Models mode: lists, viewport, object tree, inspector, record fields |
| `src/models_cli.rs` | `--models-check`, `--objects`, `--render`, `--fbx` and `--fbx-check` |
| `src/fbx.rs` | the binary FBX writer (and a reader for its own files) |
| `src/fbx_export.rs` | the FBX export: skeleton, skinned mesh, materials, baked motions, the skinning check |
| `tests/blender_fbx.py` | imports an export in Blender and compares it with the game's vertex positions |
| `src/paths.rs` | finding the extracted disc, loading files, the output folder |
| `src/aklz.rs` | AKLZ decompression |
| `src/gvr.rs` | GVR textures |
| `src/ninja/` | MLD containers (`mld.rs`), chunk models (`njcm.rs`), motions (`motion.rs`), posing and skinning (`pose.rs`) |
| `src/scene.rs` | an opened MLD with textures resolved by name |
| `src/render.rs` | the CPU rasterizer, with the per-pixel object buffer, highlight and skeleton |
| `src/sct/mod.rs` | SCT parsing, instruction decoding, whole-file walk |
| `src/sct/ops.rs` | the 266-entry command table (generated from `tools/assets/script.py` and docs/scripts.md) |
| `src/sct/text.rs` | message text: 0x7F spaces, Shift-JIS, `\h(…)` speaker, `\n` |
| `src/sct/view.rs` | the readable listing shared by the window and `--dump` |
