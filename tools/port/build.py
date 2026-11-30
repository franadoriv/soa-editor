#!/usr/bin/env python3
"""Build the PC port (docs/port.md). Run from the repository root, after the matching build:

    python tools/port/build.py [--jobs N] [--clean]

On Windows it builds build/port-win/soal.exe with the LLVM installer's clang (32-bit, MSVC libraries);
in WSL or Linux, build/port/soal with clang-18 and gcc-multilib (32-bit libc). On Apple Silicon it
builds build/port-macos/soal and a macOS application bundle. All targets need the matching build's
outputs in build/GEAE8P (dtk's split objects give the relocations). The program loads the DOL and
disc files when it runs.

What it does:
  1. writes the address of every data symbol (config/GEAE8P/symbols.txt) as a linker script, so the
     game's globals resolve into the loaded DOL image at their original addresses;
  2. lists every word of the image that holds a function's address (from dtk's objects), for the
     loader to replace with the PC function;
  3. compiles the game, Ninja, the chosen SDK sources and port/guest with tools/port/becc.py
     (big-endian memory), and port/host normally. In two stages: first every source to LLVM IR, which
     gives the types of every function defined; then the IR to objects, with each call checked against
     its callee's types (the sources call functions that take floats without a prototype);
  4. writes a stub for every function still missing, and links the program.

A unit that fails to compile is reported and left out; its functions become stubs.
"""

import argparse
import concurrent.futures
import json
import os
import platform
import plistlib
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WINDOWS = os.name == "nt"
MACOS = sys.platform == "darwin" and platform.machine() == "arm64"
WASI_SDK = Path(os.environ.get("WASI_SDK_PATH", ROOT / "build/macos-toolchain/wasi-sdk-34.0-arm64-macos")).resolve()
CLANG = os.environ.get("BECC_CLANG", str(WASI_SDK / "bin/clang") if MACOS else
                       r"C:\Program Files\LLVM\bin\clang.exe" if WINDOWS else "clang-18")
TRIPLE = os.environ.get("BECC_TARGET", "wasm32-wasip1" if MACOS else
                        "i686-pc-windows-msvc" if WINDOWS else "i386-linux-gnu")
os.environ["BECC_CLANG"], os.environ["BECC_TARGET"] = CLANG, TRIPLE  # for the compiler wrapper
sys.path.insert(0, str(Path(__file__).resolve().parent))
import becc  # noqa: E402  (the compiler wrapper, for its signature reader)
VERSION = "GEAE8P"
OUT = ROOT / "build" / ("port-macos" if MACOS else "port-win" if WINDOWS else "port")
GEN, OBJ, LOG, FILTERED = OUT / "gen", OUT / "obj", OUT / "log", OUT / "filtered"
PROGRAM = OUT / ("soal.exe" if WINDOWS else "soal")
TARGET = "--target=" + TRIPLE
NM = str(WASI_SDK / "bin/llvm-nm") if MACOS else str(Path(CLANG).with_name("llvm-nm.exe")) if WINDOWS else "nm"
# Data symbols of the DOL that host code names itself (port/host/os.c).
HOST_DOL_NAMES = {"__OSArenaLo", "__OSArenaHi"}
SHIM = ["-include", "port/include/port_shim.h"]
SDK_INCLUDES = ["-I", "port/include/sdk", "-I", "extern/include", "-I", "extern/sdk/include",
                "-I", "extern/sdk/libc", "-I", f"build/{VERSION}/include"]
LUA_CORE = [
    "lapi", "lctype", "ldebug", "ldo", "ldump", "lfunc", "lgc",
    "lmem", "lobject", "lopcodes", "lstate", "lstring", "ltable",
    "ltm", "lundump", "lvm", "lzio", "lauxlib",
]

# name -> (sources, clang options); every group but "host" goes through becc.
GROUPS = {
    # The game's own `main` is the console's entry point; the PC program has its own. Game code hands
    # the original compiler's va_list record to vsprintf and vprintf (port/host/varargs.c).
    # The game's files are in folders by subsystem; their stems are unique (tools/move_units.py).
    "game": (["src/game/**/*.c"], ["-std=gnu89", "-w", "-Dmain=game_main", "-Dvsprintf=port_vsprintf",
                                "-Dvprintf=port_vprintf", "-I", "include",
                                "-I", f"build/{VERSION}/include", *SHIM]),
    "ninja": (["extern/ninja/src/ninja/*.c"], ["-std=gnu89", "-w", "-I", "extern/ninja/include",
                                               *SDK_INCLUDES, *SHIM]),
    # SDK sources that run as they are: they compute on memory, or (GX) write the graphics FIFO, which
    # the port receives. They are libraries: where port/guest or port/host defines one of their
    # functions (the ones that touch other hardware), the port's is used (collect_signatures).
    "sdk": (["extern/sdk/dolphin/os/OSAlloc.c", "extern/sdk/dolphin/os/OSArena.c",
             "extern/sdk/dolphin/os/OSTime.c",
             "extern/sdk/dolphin/mtx/*.c", "extern/sdk/dolphin/pad/PadClamp.c",
             "extern/sdk/dolphin/tpl/tpl.c", "extern/sdk/dolphin/gx/*.c",
             # The memory card library, without the files that talk to the card as a device
             # (CARDMount.c, CARDUnlock.c, and CARDRdwr.c of the other tree): port/guest/card_io.c.
             *("extern/sdk/dolphin/card/CARD%s.c" % name for name in (
                 "Bios", "Block", "Check", "Create", "Delete", "Dir", "Format", "Open", "Read", "Stat",
                 "StatEx", "Write"))],
            ["--library", "-std=gnu89", "-w", "-DVERSION=0", "-DCARD_PATCH_2003=0", *SDK_INCLUDES, *SHIM]),
    # Two GX files come from another project's tree, with its own headers.
    "ffcc": (["extern/ffcc/src/gx/GXTransform.c", "extern/ffcc/src/gx/GXDisplayList.c"],
             ["--library", "-std=gnu89", "-w", "-DNDEBUG=1", "-D__GEKKO__", "-DBUILD_VERSION=0", "-DVERSION_GCCE6W",
              "-I", "extern/ffcc/include", "-I", "extern/ffcc/include/dolphin", "-I", "extern/ffcc/src",
              "-I", "extern/ffcc/include/TRK_MINNOW_DOLPHIN", *SHIM]),
    # MusyX, the sound library, as it is: its hardware layer talks to the audio interface and the sound
    # processor, which port/host/sound.c provides.
    "musyx": (["extern/musyx/src/musyx/runtime/*.c", "extern/musyx/src/musyx/runtime/*/*.c"],
              ["-std=gnu99", "-w", "-DMUSY_TARGET=MUSY_TARGET_DOLPHIN", "-DMUSY_VERSION_MAJOR=2",
               "-DMUSY_VERSION_MINOR=0", "-DMUSY_VERSION_PATCH=0", "-I", "extern/musyx/include",
               "-I", "extern/include/compat", *SDK_INCLUDES, *SHIM]),
    "guest": (["port/guest/*.c"], ["-std=gnu99", "-Wall", "-I", "port/include", *SDK_INCLUDES, *SHIM]),
    # Linux: 64-bit file offsets and inode numbers, since a 32-bit stat fails on the Windows drive under
    # WSL. Windows: the C library's names without its deprecation warnings. Frame pointers are kept, as
    # the game's code keeps them, so that a backtrace (a fault, SOAL_TRACE=caller) reaches the callers.
    "host": (["port/host/*.c", "tools/lua/no_parser.c",
              *(f"extern/lua/src/{name}.c" for name in LUA_CORE)],
             ["-std=gnu99", "-Wall", "-O2", "-fno-omit-frame-pointer", "-I", "port/include",
              "-I", "extern/lua/src", "-DLUA_ANSI",
                                 *(["-D_CRT_SECURE_NO_WARNINGS"] if WINDOWS else ["-g", "-D_FILE_OFFSET_BITS=64"])]),
}
# Port-only source substitutions. The port compiles a filtered copy under build/port*/filtered;
# the original file stays as the matching build needs it.
PATCHES = {
    # Bind an optional bytecode chunk to each successfully loaded field SCT.
    "src/game/script/rdt_scriptact.c": [
        ("s32 scptLoad(const char *fileName)\n{",
         "extern void port_lua_scene_load(const char *);\n"
         "extern void port_lua_scene_unload(void);\n"
         "extern void port_script_trace_load(const char *);\n"
         "s32 scptLoad(const char *fileName)\n{"),
        ("    sndTrimSceneAudio();\n    SCPT_FREE(lbl_8030CEA0.bytecode);",
         "    port_lua_scene_unload();\n    sndTrimSceneAudio();\n    SCPT_FREE(lbl_8030CEA0.bytecode);"),
        ("        return 1;\n    }\n    return 0;\n}\n\n/* NON_MATCHING: scptUnload",
         "        port_lua_scene_load(fileName);\n        port_script_trace_load(fileName);\n        return 1;\n    }\n"
         "    return 0;\n}\n\n/* NON_MATCHING: scptUnload"),
        ("    s32 byteIndex;\n    effScreenReleaseAndReset();",
         "    s32 byteIndex;\n    port_lua_scene_unload();\n    effScreenReleaseAndReset();"),
    ],
    # Run the optional Lua scheduler on the same game updates as the SCT interpreter, and report every
    # instruction dispatched to the optional trace for the editor (port/host/script_trace.c).
    "src/game/script/scpt_runtime.c": [
        ("s32 scptDispatchCommand(u32 **pc, s32 singleCommand)\n{\n"
         "    scptRuntimeCommandRecord record;\n    s16 result;\n",
         "extern void port_script_trace(const void *, const void *, int);\n"
         "s32 scptDispatchCommand(u32 **pc, s32 singleCommand)\n{\n"
         "    scptRuntimeCommandRecord record;\n    s16 result;\n"
         "    port_script_trace(*pc, (const void *)lbl_8030CEA0.bytecode, pc == &lbl_8030CEA0.cursor);\n"),
        ("void scptUpdate(void)\n{", "extern void port_lua_script_tick(void);\nvoid scptUpdate(void)\n{"),
        ("if (lbl_803473E4 == 1 || lbl_803473B4 == 1 || lbl_803475D8 == 1) return;\n"
         "    scptUpdateLoopingCameraPath();",
         "if (lbl_803473E4 == 1 || lbl_803473B4 == 1 || lbl_803475D8 == 1) return;\n"
         "    port_lua_script_tick();\n    scptUpdateLoopingCameraPath();"),
    ],
    # The header declares `bool salInitDsp(u32)` and a non-static salStartDsp.
    "extern/musyx/src/musyx/runtime/hw_dolphin.c": [
        ("u32 salInitDsp() {", "bool salInitDsp(u32 unused) {"),
        ("static void salStartDsp(u16 *cmdList) {", "void salStartDsp(u16 *cmdList) {"),
    ],
    # Declared `BOOL OnReset(BOOL f);` at the top and defined static at the end (an error to clang
    # outside its Microsoft mode).
    "extern/sdk/dolphin/card/CARDBios.c": [
        ("static BOOL OnReset(BOOL f) {", "BOOL OnReset(BOOL f) {"),
    ],
}
if MACOS:
    PATCHES["extern/musyx/src/musyx/runtime/hw_dolphin.c"] += [
        (f"static void {name}() {{", f"static void {name}(void *task) {{ (void)task;")
        for name in ("dspInitCallback", "dspResumeCallback", "dspDoneCallback")
    ]
DATA_SECTIONS = {".rodata", ".data", ".bss", ".sdata", ".sbss", ".sdata2", ".sbss2", ".ctors", ".dtors"}
# Variables the SDK headers pin to hardware or low-memory addresses (AT_ADDRESS).
FIXED = {"__OSBusClock": 0x800000F8, "__OSCoreClock": 0x800000FC,
         "__GXWGFifo": 0xCC008000, "GXWGFifo": 0xCC008000,
         "__OSPhysicalMemSize": 0x80000028, "__OSTVMode": 0x800000CC, "__OSActiveThreadQueue": 0x800000DC,
         "__OSCurrentThread": 0x800000E4, "__OSSimulatedMemSize": 0x800000F0, "__gUnkThread1": 0x800000D8,
         "__EXIProbeStartTime": 0x800030C0, "__OSWirelessPadFixMode": 0x800030E0,
         "__gUnknown800030E3": 0x800030E3, "__OSDeviceCode": 0x800030E6,
         "__OSExecParams": 0x800030F0, "__OSAppLoaderOffset": 0x800030F4}
IDENT = re.compile(r"[A-Za-z_]\w*$")
SYMBOL = re.compile(r"^(\S+)\s*=\s*(\.\w+):0x([0-9A-Fa-f]+);(.*)$")


def read_symbols():
    """Return ({data name: address}, {function name}) from symbols.txt."""
    data, functions, clash = {}, set(), set()
    for line in (ROOT / "config" / VERSION / "symbols.txt").read_text(encoding="latin-1").splitlines():
        match = SYMBOL.match(line)
        if not match or not IDENT.match(match[1]):
            continue
        name, section, address = match[1], match[2], int(match[3], 16)
        if section in DATA_SECTIONS:
            if data.get(name, address) != address:
                clash.add(name)
            data[name] = address
        elif "type:function" in match[4]:
            functions.add(name)
    for name in clash:  # the same local name in two units: no single address to give it
        del data[name]
    data.update(FIXED)
    return data, functions


def write_if_changed(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.is_file() or path.read_text(encoding="utf-8") != text:
        path.write_text(text, encoding="utf-8")


# -- function addresses stored in data ------------------------------------------------------------------


def split_bases():
    """{unit object stem: {section: start address}} from splits.txt."""
    bases, unit = {}, None
    for line in (ROOT / "config" / VERSION / "splits.txt").read_text(encoding="latin-1").splitlines():
        if line and not line[0].isspace() and line.endswith(":") and line != "Sections:":
            unit = bases.setdefault(line[:-1].rsplit(".", 1)[0], {})
        elif unit is not None:
            match = re.match(r"\s+(\.\w+)\s+start:0x([0-9A-Fa-f]+)", line)
            if match:
                unit[match[1]] = int(match[2], 16)
    return bases


def function_slots(functions, data):
    """[(address of the word, function name)] for every data word that holds a function's address."""
    bases, slots = split_bases(), {}
    # dtk's list of the current units: the obj folder also keeps objects of earlier configurations.
    units = json.loads((ROOT / "build" / VERSION / "config.json").read_text())["units"]
    for entry in units:
        path, unit_name = ROOT / entry["object"], entry["name"].rsplit(".", 1)[0]
        blob = path.read_bytes()
        if blob[:6] != b"\x7fELF\x01\x02":
            continue
        shoff, = struct.unpack_from(">I", blob, 0x20)
        shentsize, shnum, shstrndx = struct.unpack_from(">HHH", blob, 0x2E)
        sections = [struct.unpack_from(">IIIIIIIIII", blob, shoff + i * shentsize) for i in range(shnum)]

        def string(table, offset):
            start = sections[table][4] + offset
            return blob[start:blob.index(b"\0", start)].decode("latin-1")

        names = [string(shstrndx, s[0]) for s in sections]
        symbols = {}  # symbol table section -> [(name, value, section index)]

        def symbol_table(index):
            if index not in symbols:
                table, strings = sections[index], sections[index][6]
                symbols[index] = [
                    (string(strings, name), value, shndx)
                    for name, value, _, _, _, shndx in (
                        struct.unpack_from(">IIIBBH", blob, table[4] + i * 16) for i in range(table[5] // 16))]
            return symbols[index]

        def base_of(target, symtab):
            """Where this object's section lies in the DOL."""
            # Data no named unit owns sits in dtk's automatic units, whose name carries the address.
            automatic = re.match(r"auto_\d+_([0-9A-Fa-f]{8})_", path.stem)
            if automatic:
                return int(automatic[1], 16)
            for name, value, shndx in symbol_table(symtab):
                if shndx == target and name in data:
                    return data[name] - value
            unit = bases.get(unit_name, {})
            if names[target] in unit:
                return unit[names[target]]
            raise SystemExit("%s: no address for section %s" % (path, names[target]))

        for section in sections:
            if section[1] != 4:  # SHT_RELA
                continue
            target, symtab = section[7], section[6]
            if sections[target][2] & 4:  # relocations of code
                continue
            base = None
            for i in range(section[5] // 12):
                offset, info, addend = struct.unpack_from(">IIi", blob, section[4] + i * 12)
                if info & 0xFF != 1 or addend != 0:  # R_PPC_ADDR32 to the start of a symbol
                    continue
                name = symbol_table(symtab)[info >> 8][0]
                if name in functions:
                    if base is None:
                        base = base_of(target, symtab)
                    slots[base + offset] = name
    return sorted(slots.items())


# -- compiling ------------------------------------------------------------------------------------------


def needs_filter(source):
    return re.search(rb"\basm\b", source.read_bytes()) is not None


def up_to_date(obj, stamp):
    dep = obj.with_suffix(".d")
    if not obj.is_file() or not dep.is_file() or obj.stat().st_mtime < stamp:
        return False
    newest = obj.stat().st_mtime
    # "target: file file ...", continued with a backslash at line ends; a space in a name is "\ ".
    text = dep.read_text(encoding="latin-1").replace("\\\r\n", " ").replace("\\\n", " ")
    names = [word.replace("\\ ", " ") for word in re.findall(r"(?:\\ |\S)+", text.partition(": ")[2])]
    return all(Path(name).is_file() and Path(name).stat().st_mtime <= newest for name in names)


def run_logged(command, log, notes=""):
    done = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    text = notes + done.stdout + done.stderr
    log.unlink(missing_ok=True)
    if text.strip():
        log.parent.mkdir(parents=True, exist_ok=True)
        log.write_text(text, encoding="utf-8")
    return done.returncode == 0


def stage_ir(job):
    """First stage: a host source becomes its object; any other becomes LLVM IR. Both leave the
    signatures of the functions they define (name.sig), which the second stage needs from every unit."""
    group, source, flags, stamp = job
    obj = OBJ / group / (source.stem + ".o")
    sig, ir = obj.with_suffix(".sig"), obj.with_suffix(".ll")
    log = LOG / group / (source.stem + ".log")
    target = obj if group == "host" else ir
    # The dependency file of a filtered source names the filtered copy, so compare the original too.
    if up_to_date(target, max(stamp, source.stat().st_mtime)) and sig.is_file():
        return source, "fresh"
    obj.parent.mkdir(parents=True, exist_ok=True)
    notes, compiled = "", source
    patches = PATCHES.get(source.relative_to(ROOT).as_posix(), []) if group != "host" else []
    if group != "host" and (patches or needs_filter(source)):
        compiled = FILTERED / group / source.name
        compiled.parent.mkdir(parents=True, exist_ok=True)
        if needs_filter(source):
            done = subprocess.run([sys.executable, "tools/port/mwfilter.py", str(source), str(compiled)],
                                  cwd=ROOT, capture_output=True, text=True)
            notes = done.stderr
        else:
            shutil.copyfile(source, compiled)
        text = compiled.read_text(encoding="latin-1")
        for old, new in patches:
            if old not in text:
                notes += "port patch does not apply: %s\n" % old
            text = text.replace(old, new)
        if patches:
            compiled.write_text(text, encoding="latin-1")
        flags = [*flags, "-I", str(source.parent.relative_to(ROOT))]
    dep = ["-MD", "-MF", str(obj.with_suffix(".d"))]
    if group == "host":
        common = [CLANG, TARGET, "-fno-pic", *becc.X86_FLAGS, *flags]
        if MACOS:
            common += ["-I", str(GEN)]
            if source == ROOT / "extern/lua/src/ldo.c":
                # Lua protects calls using setjmp/longjmp. Use standard Wasm exception handling.
                common += ["-mllvm", "-wasm-enable-sjlj", "-mllvm", "-wasm-use-legacy-eh=false"]
        ok = run_logged([*common, "-c", *dep, str(compiled), "-o", str(obj)], log, notes)
        if ok:  # the same source as IR, only for its signatures
            listing = subprocess.run([*common, "-S", "-emit-llvm", "-O0", "-g0", str(compiled), "-o", "-"],
                                     cwd=ROOT, capture_output=True, text=True)
            sig.write_text("".join(becc.signature_lines(listing.stdout)), encoding="utf-8")
    else:
        clang_flags = [flag for flag in flags if flag != "--library"]
        ok = run_logged([sys.executable, "tools/port/becc.py", "--stage", "ir", "-o", str(obj),
                         "-ferror-limit=8", *clang_flags, *dep, str(compiled)], log, notes)
    if not ok:
        for path in (obj, ir, sig):
            path.unlink(missing_ok=True)
        return source, "failed"
    return source, "built"


def stage_object(job):
    """Second stage: rewrite a unit's IR (byte order, call signatures) and compile it."""
    group, source, flags, stamp = job
    obj = OBJ / group / (source.stem + ".o")
    ir, log = obj.with_suffix(".ll"), LOG / group / (source.stem + ".object.log")
    if group == "host":
        return source, "fresh"
    if not ir.is_file():
        return source, "failed"
    if obj.is_file() and obj.stat().st_mtime >= max(stamp, ir.stat().st_mtime, (GEN / "signatures.txt").stat().st_mtime,
                                                    (GEN / "owners.txt").stat().st_mtime):
        return source, "fresh"
    addresses = ["--addresses", str(GEN / "dol-addresses.txt")] if MACOS else []
    ok = run_logged([sys.executable, "tools/port/becc.py", "--stage", "obj", "--externs", str(GEN / "externs.txt"), *addresses,
                     "--signatures", str(GEN / "signatures.txt"), "--owners", str(GEN / "owners.txt"),
                     "--unit", "%s/%s" % (group, source.stem), "-o", str(obj)], log)
    if not ok:
        obj.unlink(missing_ok=True)
        return source, "failed"
    return source, "built"


def collect_signatures(jobs):
    """One table of every function's types, and the owner of every function defined more than once:
    the port's own definition before a library's (a group marked --library), which is how the port
    replaces single functions of the SDK."""
    table, definers, clashes = {}, {}, []
    ordered = [job for job in jobs if "--library" not in job[2]]
    ordered += sorted((job for job in jobs if "--library" in job[2]), key=lambda job: (job[0], job[1].stem))
    for group, source, flags, _ in ordered:
        sig = OBJ / group / (source.stem + ".sig")
        if not sig.is_file():
            continue
        for line in sig.read_text(encoding="utf-8").splitlines():
            name, _, rest = line.partition(" ")
            if name not in table:
                table[name] = rest
            elif table[name] != rest and "--library" not in flags:
                clashes.append(name)
            definers.setdefault(name, []).append("%s/%s" % (group, source.stem))
    write_if_changed(GEN / "signatures.txt", "".join("%s %s\n" % (name, table[name]) for name in sorted(table)))
    write_if_changed(GEN / "owners.txt", "".join(
        "%s %s\n" % (name, units[0]) for name, units in sorted(definers.items()) if len(units) > 1))
    if clashes:
        print("functions defined twice with different types: " + " ".join(sorted(set(clashes))[:20]))


def remove_orphans(jobs):
    """Outputs of sources that no longer exist would still be linked, and their logs still counted."""
    wanted = {(group, source.stem) for group, source, _, _ in jobs} | {("host", "stubs")}
    for folder in (OBJ, LOG):
        for path in folder.glob("*/*"):
            if (path.parent.name, path.name.split(".")[0]) not in wanted:
                path.unlink()


def nm(objects, flag):
    names = set()
    for start in range(0, len(objects), 200):
        out = subprocess.run([NM, flag, *map(str, objects[start:start + 200])],
                             capture_output=True, text=True).stdout
        for line in out.splitlines():
            parts = line.split()
            if flag == "-u" and len(parts) == 2 and parts[0] == "U":
                names.add(parts[1])
            elif flag != "-u" and len(parts) == 3 and parts[1] in "TDBRCGSVW":
                names.add(parts[2])
    if WINDOWS:  # 32-bit Windows objects spell a C name with an underscore before it
        names = {name[1:] if name.startswith("_") else name for name in names}
    return names


def link_windows(objects, log_name):
    """Link with lld-link. Returns (exit status, the names it could not resolve)."""
    response = OUT / "link.rsp"
    response.write_text("\n".join('"%s"' % path.relative_to(ROOT).as_posix() for path in objects) + "\n")
    link = subprocess.run([CLANG, TARGET, "-fuse-ld=lld", "@" + response.relative_to(ROOT).as_posix(),
                           "-o", str(PROGRAM), "-Wl,/LARGEADDRESSAWARE", "-Wl,/errorlimit:0", "-Wl,/SAFESEH:NO",
                           "-Wl,/DYNAMICBASE:NO",  # loaded where the map says, so that backtraces can be named
                           "-Wl,/MAP:" + str(PROGRAM.with_suffix(".map")), "-luser32", "-lgdi32", "-lwinmm", "-lxinput", "-lopengl32",
                           "-llegacy_stdio_definitions"],  # printf and its family as functions, for the game's calls
                          cwd=ROOT, capture_output=True, text=True)
    LOG.mkdir(parents=True, exist_ok=True)
    (LOG / log_name).write_text(link.stdout + link.stderr, encoding="utf-8")
    names = re.findall(r"undefined symbol: _?(\S+)", link.stdout + link.stderr)
    return link.returncode, sorted(set(names)), (link.stdout + link.stderr).splitlines()


def libc_names():
    names = set()
    for library in ("/usr/lib32/libc.so.6", "/usr/lib32/libm.so.6"):
        out = subprocess.run(["nm", "-D", "--defined-only", library], capture_output=True, text=True).stdout
        names.update(line.split()[-1].split("@")[0] for line in out.splitlines() if line.strip())
    return names


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--jobs", type=int, default=os.cpu_count())
    parser.add_argument("--clean", action="store_true")
    args = parser.parse_args()
    os.chdir(ROOT)
    if MACOS and not shutil.which(CLANG):
        parser.error(f"WASI SDK clang was not found at {CLANG}. Set WASI_SDK_PATH to the extracted SDK.")
    if sys.platform == "darwin" and not MACOS:
        parser.error("the macOS target requires Apple Silicon")
    if args.clean and OUT.exists():
        shutil.rmtree(OUT)

    data, functions = read_symbols()
    write_if_changed(GEN / "externs.txt", "".join(name + "\n" for name in sorted(data)))
    if MACOS:
        write_if_changed(GEN / "dol-addresses.txt", "".join(f"{name} {data[name]}\n" for name in sorted(data)))
        write_if_changed(GEN / "dol-addresses.h", "".join(
            f"#define {name} ((uint8_t *)0x{data[name]:08X}u)\n" for name in sorted(HOST_DOL_NAMES)))
    slots = function_slots(functions, data)
    targets = sorted({name for _, name in slots})
    write_if_changed(GEN / "funcptrs.c", "".join([
        "/* Generated by tools/port/build.py: data words of the DOL that hold a function's address. */\n",
        '#include "port_host.h"\n',
        "".join("extern void %s(void);\n" % ("game_main" if name == "main" else name) for name in targets),
        "const PortFunctionSlot port_function_slots[] = {\n",
        "".join("    {0x%08Xu, %s},\n" % (address, "game_main" if name == "main" else name)
                for address, name in slots),
        "};\nconst unsigned port_function_slot_count = %d;\n" % len(slots)]))

    # Rebuild everything when the compiler wrapper or the forced header changes.
    inputs = [
        ROOT / "tools/port/becc.py", ROOT / "tools/port/mwfilter.py", ROOT / "tools/port/build.py",
        ROOT / "port/include/port_shim.h", GEN / "externs.txt"]
    if MACOS:
        inputs += [ROOT / "tools/port/wasm_abi.py", GEN / "dol-addresses.txt"]
    stamp = max(path.stat().st_mtime for path in inputs)
    jobs = []
    for group, (patterns, flags) in GROUPS.items():
        for pattern in patterns:
            jobs += [(group, source, flags, stamp) for source in sorted(ROOT.glob(pattern))]
    jobs.append(("host", GEN / "funcptrs.c", GROUPS["host"][1], stamp))
    remove_orphans(jobs)
    failed, built = [], 0
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for source, result in pool.map(stage_ir, jobs):
            if result == "failed":
                failed.append(source)
        collect_signatures(jobs)
        for source, result in pool.map(stage_object, jobs):
            built += result == "built"
            if result == "failed" and source not in failed:
                failed.append(source)
    print("%d sources: %d compiled now, %d failed" % (len(jobs), built, len(failed)))
    adapted = sum(int(match[1]) for log in LOG.glob("*/*.log")
                  for match in re.finditer(r"becc: (\d+) calls adapted", log.read_text(encoding="utf-8")))
    print("calls rewritten to their callee's types: %d" % adapted)
    for source in failed:
        logs = "".join(log.read_text(encoding="utf-8") for log in LOG.glob("*/%s.*log" % source.stem))
        first = next((line for line in logs.splitlines() if "error" in line or "becc:" in line), "")
        print("  FAILED %s: %s" % (source.relative_to(ROOT), first[:150]))

    objects = sorted(path for path in OBJ.rglob("*.o") if path.stem != "stubs")
    if MACOS:
        if failed:
            return 1
        return link_program_macos(objects, functions, stamp)
    status = link_program_windows(objects, data, functions, stamp) if WINDOWS else \
        link_program_linux(objects, data, functions, stamp)
    if failed:
        # The program links all the same, with stubs where the failed sources' functions were: good
        # for looking at what else works, wrong for anything else.
        print("BUILD FAILED: %d source(s) did not compile; their functions are stubs in this program" % len(failed))
        return 1
    return status


def write_stubs(names, stamp):
    write_if_changed(GEN / "stubs.c", "".join([
        "/* Generated by tools/port/build.py: functions of the original program with no PC code yet. */\n",
        '#include "port_host.h"\n',
        "".join("int %s(void) { return port_stub(\"%s\"); }\n" % (name, name) for name in names)]))
    stage_ir(("host", GEN / "stubs.c", GROUPS["host"][1], stamp))
    print("stubs: %d functions without PC code (%s)" % (len(names), (GEN / "stubs.c").relative_to(ROOT).as_posix()))


def link_program_macos(objects, functions, stamp):
    from wasm_abi import rewrite_indirect_calls

    brew = shutil.which("brew") or "/opt/homebrew/bin/brew"
    dependencies = {name: Path(subprocess.check_output([brew, "--prefix", name], text=True).strip())
                    for name in ("wabt", "wasmtime", "sdl3")}
    libc = WASI_SDK / "share/wasi-sysroot/lib/wasm32-wasip1/libc.a"
    names = sorted((nm(objects, "-u") - nm(objects, "--defined-only") - nm([libc], "--defined-only")) & functions)
    unadapted = OUT / "raw.wasm"
    # Reserve the console ranges through the memory-mapped I/O at 0xCC000000.
    command = [CLANG, TARGET, f"-Wl,--initial-memory={0xD0000000}", "-Wl,-z,stack-size=2097152",
               "-Wl,--error-limit=0", *map(str, objects), str(OBJ / "host/stubs.o"), "-lsetjmp", "-o", str(unadapted)]
    write_stubs(names, stamp)
    # Discover the lowered types required by the callers of the port's existing stubs.
    bootstrap_log = LOG / "link-bootstrap.log"
    run_logged(command, bootstrap_log)
    diagnostics = bootstrap_log.read_text() if bootstrap_log.exists() else ""
    types = {"i32": "int", "i64": "long long", "f32": "float", "f64": "double", "void": "void"}
    hints = {}
    for match in re.finditer(r"signature mismatch: (\w+)\n>>> defined as \(([^)]*)\) -> (\w+)", diagnostics):
        hints.setdefault(match[1], (match[2], match[3]))
    stubs = ['#include "port_host.h"']
    for name in names:
        parameters, result = hints.get(name, ("", "i32"))
        args = ", ".join(f"{types[kind]} arg{index}" for index, kind in enumerate(parameters.split(", "))
                         if kind) or "void"
        action = "" if result == "void" else "return "
        stubs.append(f'{types[result]} {name}({args}) {{ {action}port_stub("{name}"); }}')
    write_if_changed(GEN / "stubs.c", "\n".join(stubs) + "\n")
    stage_ir(("host", GEN / "stubs.c", GROUPS["host"][1], stamp))
    if not run_logged([*command, "-Wl,--fatal-warnings"], LOG / "link.log"):
        print((LOG / "link.log").read_text()[:6000])
        return 1

    wabt, wasmtime, sdl = (dependencies[name] for name in ("wabt", "wasmtime", "sdl3"))
    wat = OUT / "guest.wat"
    module = OUT / "guest.wasm"
    aot = OUT / "guest.cwasm"
    subprocess.run([wabt / "bin/wasm2wat", "--generate-names", unadapted, "-o", wat], check=True)
    wat.write_text(rewrite_indirect_calls(wat.read_text()))
    subprocess.run([wabt / "bin/wat2wasm", "--debug-names", wat, "-o", module], check=True)
    # The CLI defaults to the copying collector; the C API defaults to DRC.
    subprocess.run([wasmtime / "bin/wasmtime", "compile", "-C", "collector=drc", "-W", "exceptions=y",
                    "-o", aot, module], check=True)
    subprocess.run(["/usr/bin/clang", "-arch", "arm64", "-O2", "-Wall", "-Wextra", "-DGL_SILENCE_DEPRECATION",
                    "-DSOAL_NATIVE_GL", "-I", "port/include", "-I", "port/host",
                    "-I", wasmtime / "include", "-I", sdl / "include",
                    "port/macos/main.c", "port/host/gfx_gl.c", "port/host/log.c", "-framework", "OpenGL",
                    "-L", wasmtime / "lib", "-L", sdl / "lib", "-lwasmtime", "-lSDL3",
                    f"-Wl,-rpath,{wasmtime / 'lib'}", f"-Wl,-rpath,{sdl / 'lib'}",
                    f"-Wl,-sectcreate,__DATA_CONST,__soal_guest,{aot}", "-o", PROGRAM], check=True)
    bundle = OUT / "Skies of Arcadia Legends.app" / "Contents"
    executables = bundle / "MacOS"
    executables.mkdir(parents=True, exist_ok=True)
    # Keep a running app's mapped executable intact when building a new one.
    with tempfile.TemporaryDirectory(dir=executables) as staging:
        executable = Path(staging) / "soal"
        shutil.copy2(PROGRAM, executable)
        executable.replace(executables / "soal")
    (bundle / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleExecutable": "soal", "CFBundleIdentifier": "local.soal.port",
        "CFBundleName": "Skies of Arcadia Legends", "CFBundlePackageType": "APPL",
        "NSHighResolutionCapable": True,
    }))
    print("linked " + PROGRAM.relative_to(ROOT).as_posix())
    return 0


def link_program_linux(objects, data, functions, stamp):
    undefined, defined = nm(objects, "-u"), nm(objects, "--defined-only")
    library = libc_names()
    # Only the data symbols our own objects name get an address. Offering every symbol of the DOL would
    # also satisfy the C library's own references (errno is a DOL symbol too) and break the loader.
    wanted = sorted((undefined - defined) & set(data), key=lambda name: data[name])
    clashes = [name for name in wanted if name in library]
    if clashes:
        print("data symbols that are also C library symbols (rename them for the port): " + " ".join(clashes))
    write_if_changed(GEN / "symbols.ld", "".join(
        "%s = 0x%08X;\n" % (name, data[name]) for name in wanted if name not in library))
    missing = sorted(undefined - defined - set(data) - library)
    not_functions = [name for name in missing if name not in functions and name != "game_main"]
    write_stubs([name for name in missing if name not in not_functions], stamp)
    if not_functions:
        print("unresolved names that are not functions of the DOL: " + " ".join(not_functions[:40]))

    objects = sorted(OBJ.rglob("*.o"))
    response = OUT / "link.rsp"
    response.write_text("\n".join(str(path.relative_to(ROOT)) for path in objects) + "\n")
    link = subprocess.run([CLANG, TARGET, "-no-pie", "-fno-pic", "-g", "@" + str(response.relative_to(ROOT)),
                           str((GEN / "symbols.ld").relative_to(ROOT)), "-lm", "-o", str(PROGRAM)],
                          capture_output=True, text=True)
    LOG.mkdir(parents=True, exist_ok=True)
    (LOG / "link.log").write_text(link.stdout + link.stderr, encoding="utf-8")
    if link.returncode:
        lines = (link.stdout + link.stderr).splitlines()
        print("link FAILED (%d lines, build/port/log/link.log):" % len(lines))
        print("\n".join(line[:200] for line in lines[:25]))
        return 1
    print("linked " + PROGRAM.relative_to(ROOT).as_posix())
    return 0


def link_program_windows(objects, data, functions, stamp):
    """The same on Windows. There is no linker script: the data symbols' addresses are absolute
    symbols of an assembled file. And no list of the C library's names: a first link without stubs
    tells which names nothing defines."""
    guest = [path for path in objects if path.parent.name != "host"]
    host = [path for path in objects if path.parent.name == "host"]
    by_guest, by_host, defined = nm(guest, "-u"), nm(host, "-u"), nm(objects, "--defined-only")
    wanted = (by_guest - defined) & set(data)
    # A name host code also uses is the C library's there (errno), and cannot be the DOL's as well.
    clashes = sorted(name for name in wanted if name in by_host and name not in HOST_DOL_NAMES)
    if clashes:
        print("data symbols that are also C library symbols (rename them for the port): " + " ".join(clashes))
    wanted = sorted((wanted | (by_host & HOST_DOL_NAMES & set(data))) - set(clashes), key=lambda name: data[name])
    write_if_changed(GEN / "symbols.s", "".join(
        "    .globl _%s\n    .set _%s, 0x%08X\n" % (name, name, data[name]) for name in wanted))
    symbols = GEN / "symbols.o"
    if not symbols.is_file() or symbols.stat().st_mtime < (GEN / "symbols.s").stat().st_mtime:
        subprocess.run([CLANG, TARGET, "-c", str(GEN / "symbols.s"), "-o", str(symbols)], check=True)
    status, unresolved, lines = link_windows([*objects, symbols], "link-first.log")
    stubs = [name for name in unresolved if name in functions]
    others = [name for name in unresolved if name not in functions]
    write_stubs(stubs, stamp)
    if others:
        print("unresolved names that are not functions of the DOL: " + " ".join(others[:40]))
    status, unresolved, lines = link_windows([*sorted(OBJ.rglob("*.o")), symbols], "link.log")
    if status:
        print("link FAILED (%d lines, %s):" % (len(lines), (LOG / "link.log").relative_to(ROOT).as_posix()))
        print("\n".join(line[:200] for line in lines[:25]))
        return 1
    print("linked " + PROGRAM.relative_to(ROOT).as_posix())
    return 0


if __name__ == "__main__":
    sys.exit(main())
