# Read-only asset explorer

Run from the repository root with Python 3.9 or newer. Parsing, PNG encoding and
DSP decoding use only the Python standard library. Disc-image input additionally
uses the existing `tools/bin/nodtool-windows-x86_64.exe`; extracted directories
need no external program. The matching build is not involved.

```powershell
python -m tools.assets.explorer --root extracted/GEAE8P list
python -m tools.assets.explorer --root extracted/GEAE8P list --glob '*.mld'
python -m tools.assets.explorer --root extracted/GEAE8P show player.mld
python -m tools.assets.explorer --root extracted/GEAE8P decompress player.mld --out decoded/player.mld
python -m tools.assets.explorer --root extracted/GEAE8P export ts000899.gvr --out textures --mipmaps
python -m tools.assets.explorer --root extracted/GEAE8P export opening.bnr --out banner
python -m tools.assets.explorer --root extracted/GEAE8P export ea_mc_icon.tpl --out icon
python -m tools.assets.explorer --root extracted/GEAE8P export sound/455_L.dsp --out audio-example
python -m tools.assets.explorer --root extracted/GEAE8P verify --report whole-disc.json
python -m tools.assets.explorer --root extracted/GEAE8P scripts --report scripts.json
python -m tools.assets.explorer --root extracted/GEAE8P disasm field/me002a.sct --from 0 --to 200
python -m tools.assets.scene_references --root extracted/GEAE8P --report scene-references.json --markdown scene-usage.md
python -m tools.assets.sct_roundtrip --root extracted/GEAE8P check
python -m tools.assets.sct_roundtrip --root extracted/GEAE8P export field/me002a.sct --out me002a.sctasm
python -m tools.assets.sct_roundtrip assemble me002a.sctasm --out me002a-rebuilt.sct
python -m tools.assets.sct_roundtrip insert-wait me002a.sctasm --word 240 --frames 3 --out me002a-insert.sctasm
python -m tools.assets.sct_roundtrip assemble me002a-insert.sctasm --out me002a-insert.sct
python -m tools.assets.sct_roundtrip remove-wait me002a-insert.sctasm --word 240 --out me002a-restored.sctasm
python -m tools.assets.sct_roundtrip --root extracted/GEAE8P set-wait field/me002a.sct --word 44154 --frames 30 --out trial.sct
```

`--root` accepts the extraction root, its `files/` directory, or a disc image:

```powershell
python -m tools.assets.explorer --root 'orig/GEAE8P/Skies of Arcadia Legends (USA).rvz' list --glob '*.gvr'
```

Image input is extracted once into `extracted/assets-input/<source-key>/`. The key
uses the image path, size and modification time; delete that ignored cache if the
image was changed while preserving all three. For a deliberate re-extraction,
use nodtool directly with a new ignored destination. All five system files remain
in the extraction's `sys/`; the explorer scans the game files under `files/`.

Every explorer export and JSON report goes beneath
`extracted/assets-output/`. `--out` and `--report` are **relative to that folder**.
Absolute paths, traversal, redirected output roots and existing destinations are
rejected. Use a different output name for another run. The input files are never
changed, and the explorer never invokes Git, a compiler, or the game's loaders.
The older `tools/recon/aklz.py` interface still works; its historical optional
output argument is unrestricted, so use this explorer when output confinement
is required.

## Commands and coverage

| Command | Behavior |
|---|---|
| `list [--glob PATTERN]` | Extension/type, stored size, advertised decoded size, compression and relative path. Reads only the first 16 bytes of each file. |
| `show FILE` | JSON directories, bounded entries, MLD model/motion offset lists, chunk links, NJCM child/sibling graphs, texture palettes/mip levels and explicit issues. Text payloads and embedded names are omitted. |
| `decompress FILE --out PATH` | AKLZ decoding, or an unchanged copy for raw input. Reports consumed length through `show`/`verify`. |
| `export FILE --out FOLDER [--mipmaps]` | PNGs from embedded/standalone GVR, TPL and BNR1; mono WAV from a standalone DSP file. |
| `verify [--glob PATTERN] [--report PATH]` | Every selected file, including raw files; AKLZ consumption, directory bounds, chunk adjacency, POF0 locations/targets, object graphs, texture sizes, DSP headers/predictors. The report records coverage separately from successful parsing of opaque data. |
| `scripts [--glob PATTERN] [--report PATH]` | Decodes every SCT script from its labels with the command grammar in `script.py` and fails on decode errors, overlapping instructions, branches outside the code or pointers into instructions; classifies unreached words. Prints totals only. See [scripts.md](../../docs/scripts.md). |
| `disasm FILE [--from WORD] [--to WORD]` | Listing of one SCT script: labels by index, commands with RPN expressions and branch targets. Text blocks and names appear as lengths and addresses, never as content. `&` marks a parallel (`0x0D`) command, `~` a byte-swapped opcode. |
| `scene_references --root ROOT [--report PATH]` | Separate module: scans literal scene transitions in SCT scripts and scene-name strings in `sys/main.dol`. JSON includes source file, opcode and word index for each SCT reference and DOL offsets. |

PNG supports every GVR pixel format found in this disc: RGB565, RGB5A3, RGBA8,
C4, C8 and CMPR. C4/C8 need an embedded palette. RGB565 and RGB5A3 palettes are
present on this disc; IA8 palettes are also implemented. The two GVRs marked as
using an external palette can be inspected, but cannot be colored without that
palette. The decoder also implements GX I4/I8/IA4/IA8/C14X2 for research; those
pixel formats were not found in this disc's GVRs. Mipmaps are exported as separate
PNGs when requested. CMPR uses the GameCube's 3/8 interpolation and transparent
average color, following the hardware behavior documented in Dolphin's decoder.

DSP WAV exports preserve the file's sample rate and sample count, decode signed
ADPCM nibbles with the supplied coefficients/history, and clamp to PCM16. They
remain mono; left/right disc files are separate channels. Loop metadata is shown
but is not written into WAV. `.samp`/`.info` banks remain structural research:
guessing coefficient ownership would make an unreliable audio export.

This explorer does not decode meshes. Vertex and polygon chunks, skinning,
transforms and motions are documented in [models.md](../../docs/models.md) and
implemented by the native editor (`tools/soa-editor`, Models mode and
`--render`). `show` still supplies the model object graph.

### Scene reference audit

`scene_references` reads the extracted `field/me*.sct` files with the existing SCT
decoder. It finds destinations named by map-change commands (43, 210, 214 and 257)
and the two fixed-destination commands (115 and 238), then checks whether the
destination SCT and corresponding `a*.mld` map file are present. When the
extraction includes `sys/main.dol`, it also finds scene-name strings there. A
candidate has neither a literal incoming transition from a *different* SCT nor
a matching DOL string. The loader also forms the part of scene 99 from sky-map
state, so its variants are reported separately from unexplained candidates.
Self-links do not establish an entry from the rest of the game. The JSON report
records every matching reference and any malformed or missing target. `--markdown`
writes a compact report with counts and scene IDs. It never writes game data into
the repository; reports go under ignored `extracted/assets-output/`.
The command exits with code 1 when it finds an unresolved transition. The US
disc currently has 24 such instructions, all targeting missing SCTs. One
command uses a bare scene stem without `.sct`, which the audit resolves to the
corresponding SCT filename.

The candidate count is not a count of unused scenes. The executable can
construct a name, saves can restore a scene, and battle selection or computed
transitions can choose one without a literal reference. Conversely, a literal
reference may sit in a branch that normal play never takes. All 67 `me5xx`
battle scripts have an incoming command-210 reference in this corpus.
Establishing actual use requires tracing all entry paths or exercising the game.

### SCT round-trip proof of concept

`sct_roundtrip export` writes a text assembly with version fields, raw label
name slots, one address-anchored line per decoded instruction, raw word runs,
and final partial bytes. Instruction lines carry the numeric opcode, exact
hexadecimal words and a mnemonic comment. Editing words in place keeps offsets
stable; `assemble` validates the annotated instructions and writes an SCT.
Both files live under ignored `build/sct-poc/`, and output files are never
overwritten. `check` tests the complete SCT -> text -> SCT path in memory for
every selected file, byte for byte. Input is decompressed with the same AKLZ
reader as the explorer. `--glob` selects a subset; the default is every `.sct`.

`sct_roundtrip set-wait` makes one fixed-width edit: `--word` is the code word
index of a decoded `wait` instruction whose operand is a single float literal.
The output is an uncompressed SCT under ignored `build/sct-poc/`; the tool
checks that no bytes outside the operand changed. `insert-wait` adds a four-word
wait before a decoded wait; `remove-wait` deletes a four-word wait. Both rewrite
the text assembly with shifted word addresses and relocate directory labels,
decoded `if`/`switch`/`goto`/`gosub` branches and decoded text/name pointers.
An entry aimed at the splice point aims at the inserted instruction or its
successor after removal. The commands reject references into removed code,
data pointers at the insertion point, nested deferred instructions and goto
offsets the original interpreter misreads.

This remains an address-anchored format: arbitrary manual insertion, removal of
other opcodes, and references hidden in unreachable data are not handled. The
generated SCT has been decoded but not run in the game. This is not a Lua
compiler or a high-level decompiler, and it never writes to the disc image or
extracted source files.

### Restricted Lua-syntax SCT listing

`sct_lua` exports the same lossless representation as literal Lua calls:
`sct.version`, `sct.label`, `sct.op`, `sct.raw` and `sct.tail`. A four-word
constant `wait` appears as `sct.wait(word, frames)` and can be edited as a frame
count. Unknown operands and unreachable data remain hexadecimal. The assembler
parses only this literal-call grammar; it does not run arbitrary Lua code or
translate general Lua control flow into SCT. The listing is therefore suitable
for byte-exact round trips and small supported edits, not yet a high-level
cutscene source language.

```sh
python -m tools.assets.sct_lua --root extracted/GEAE8P check
python -m tools.assets.sct_lua --root extracted/GEAE8P export field/me002a.sct --out example.lua
python -m tools.assets.sct_lua assemble example.lua --out field/me002a.sct
```

Output stays under ignored `build/sct-poc/`; the port can load the assembled
SCT through `SOAL_SCT_DIR` when placed at the same relative `field/` path.

### Compile a literal Lua scene subset to SCT

`lua_to_sct` accepts one `scene.flag(index, true/false)` or `scene.wait(frames)`
call per line. It rejects all other Lua statements. It preserves the local
SCT's code and labels, appends the compiled commands, redirects its `loop`
label to them and then jumps to the original loop target. This is a loop
prelude, so its commands run each time the scene's loop restarts. It is not a
byte-exact decompilation of the template.

```sh
python -m tools.assets.lua_to_sct scene.lua --template field/me002a.sct \
  --out override/field/me002a.sct
```

`scene.lua` is read from `build/sct-poc/`, and the output is written there.
Set `SOAL_SCT_DIR=build/sct-poc/override` to load it in the PC port.

## Verification and limitations

See [formats.md](../../docs/formats.md) for exact layouts, evidence, proposed
function names and corpus counts. Verification exit codes are `0` for no reported
issues, `1` for corpus/structure issues, and `2` for command/input errors. A code-1
result on the original US disc is expected: five MLK directories do not obey the
regular layout, and three signature/resource checks need investigation. The tool
does not silently repair them. A directory failure currently stops interpretation
of that directory; `verify` still scans its bounded resource candidates.

Successful parsing does not establish all semantics. Reports label opaque records,
partial headers and offset-only checks. The chunk scanner can encounter magic
inside payload bytes; invalid candidates are reported with offsets and must not
automatically be treated as corrupt assets. Counts include repeated copies of a
resource in different files, but do not double-count repeated pointer references
inside one file.

```powershell
python -m unittest tools.assets.test_assets -v
```

Tests construct synthetic buffers for compression, malformed offsets, POF0,
palettes, tiling, CMPR interpolation, PNG CRCs, DSP nibbles, path confinement
and script bytecode (expressions, branches, text blocks, deferred blocks).
No disc fixture or generated asset belongs in this directory.
