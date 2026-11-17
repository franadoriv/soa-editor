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
