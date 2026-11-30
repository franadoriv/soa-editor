"""Preserve the console's 32-bit addresses and calling conventions in the macOS build."""
import re
from collections import Counter, deque

SYMBOL = re.compile(r'@(?:"([^"]+)"|([-a-zA-Z$._0-9]+))')
GLOBAL = re.compile(r'^(@(?:"[^"]+"|[-a-zA-Z$._0-9]+)) = external .*\b(?:global|constant) ')
SYMBOL_OR_STRING = re.compile(r'@(?:"[^"]+"|[-a-zA-Z$._0-9]+)|"(?:\\.|[^"\\])*"')
TYPE = re.compile(r"^  \(type \$(\w+) \(func(.*)\)\)$", re.M)
FUNCTION = re.compile(r"^  \(func (\$[^ ()]+) \(type \$(\w+)\)", re.M)
IMPORT = re.compile(r'^  \(import "[^"]+" "[^"]+" \(func (\$[^ ()]+) \(type \$(\w+)\)', re.M)
INDIRECT = re.compile(r"\bcall_indirect \$T0 \(type \$(\w+)\)")
ELEMENT = re.compile(r"^  \(elem \$\w+ \(i32.const (\d+)\) func ([^\n]+)\)$", re.M)


def ir_parameter(kind):
    base, _, extension = kind.partition(".")
    if extension in ("s", "z"):
        return base + (" signext" if extension == "s" else " zeroext")
    if extension.startswith(("v", "r")):
        attribute = "byval" if extension[0] == "v" else "sret"
        return f"ptr {attribute}([{extension[1:]} x i8])"
    return base


def rewrite_declarations(text, dol_addresses, signatures):
    """Bind DOL data to offsets in linear memory and align declarations with their callees."""
    addresses = {}
    lines = []
    for line in text.splitlines():
        declaration = GLOBAL.match(line)
        if declaration:
            spelling = declaration[1]
            name = spelling[1:].strip('"')
            if name in dol_addresses:
                addresses[spelling] = f"inttoptr (i32 {dol_addresses[name]} to ptr)"
                continue
        if line.startswith("declare ") and (symbol := SYMBOL.search(line)):
            name = symbol[1] or symbol[2]
            if name in signatures:
                result, parameters, variadic = signatures[name]
                params = [ir_parameter(value) for value in parameters]
                if variadic:
                    params.append("...")
                line = f"declare {result} {symbol[0]}({', '.join(params)})"
        lines.append(line)
    return "\n".join(SYMBOL_OR_STRING.sub(lambda match: addresses.get(match[0], match[0]), line)
                     for line in lines) + "\n"


def cast(value, source, destination):
    """Convert matching kinds of registers and discard values the caller cannot use."""
    if source == destination:
        return value
    conversion = {
        ("i32", "i64"): "i64.extend_i32_u",
        ("i64", "i32"): "i32.wrap_i64",
        ("f32", "f64"): "f64.promote_f32",
        ("f64", "f32"): "f32.demote_f64",
    }.get((source, destination))
    if conversion:
        return f"({conversion} {value})"
    effects = f"(drop {value})" if source else value
    return f"{effects} ({destination}.const 0)" if destination else effects


def adapted_call(types, expected, actual):
    given, produced = types[expected]
    taken, returned = types[actual]
    registers = {False: deque(), True: deque()}
    for index, kind in enumerate(given):
        registers[kind.startswith("f")].append((index, kind))
    values = []
    for kind in taken:
        queue = registers[kind.startswith("f")]
        if queue:
            index, source = queue.popleft()
            values.append(cast(f"(local.get {index})", source, kind))
        else:
            values.append(f"({kind}.const 0)")
    values.append("(local.get $slot)")
    call = f"(call_indirect $T0 (type ${actual}) {' '.join(values)})"
    return cast(call, returned, produced)


def rewrite_indirect_calls(text):
    """Add typed adapters for legacy callbacks in the linker's static function table."""
    if re.search(r"\btable\.(?:set|grow|copy|fill|init)\b", text):
        raise ValueError("cannot adapt indirect calls through a mutable function table")
    types = {}
    for name, body in TYPE.findall(text):
        params, results = [], []
        for tag, values in re.findall(r"\((param|result) ([^)]+)\)", body):
            (params if tag == "param" else results).extend(values.split())
        if len(results) > 1:
            raise ValueError(f"cannot adapt function {name} with more than one result")
        types[name] = (params, results[0] if results else None)

    functions = dict(FUNCTION.findall(text) + IMPORT.findall(text))
    used = Counter(INDIRECT.findall(text))
    if sum(used.values()) != len(re.findall(r"\bcall_indirect\b", text)):
        raise ValueError("unexpected indirect call format in the linked guest")
    if not used:
        return text
    table = {}
    for start, names in ELEMENT.findall(text):
        table.update((index, functions[name]) for index, name in enumerate(names.split(), int(start)))
    if not table or max(table) >= 65536:
        raise ValueError("expected a static function table of at most 65536 entries")
    ids = {name: index for index, name in enumerate(dict.fromkeys(table.values()), 1)}
    if len(ids) >= 256:
        raise ValueError("too many function signatures in the guest")
    encoded = "".join(f"\\{ids.get(table.get(index), 0):02x}" for index in range(max(table) + 1))
    # Keep this metadata outside the guest address space.
    adapters = ["  (memory $console_signatures 1 1)",
                f'  (data (memory $console_signatures) (i32.const 0) "{encoded}")']
    for expected in used:
        params, result = types[expected]
        parameter = f"(param {' '.join(params)}) " if params else ""
        returns = f"(result {result}) " if result else ""
        lines = [
            f"  (func $console_call_{expected} {parameter}(param $slot i32) {returns}(local $actual i32)",
            "    (local.set $actual (i32.load8_u $console_signatures (local.get $slot)))",
        ]
        for actual in sorted(ids, key=lambda name: (name != expected, -used[name])):
            lines += [
                f"    (if (i32.eq (local.get $actual) (i32.const {ids[actual]})) (then",
                f"      {adapted_call(types, expected, actual)}",
                "      (return)))",
            ]
        adapters.append("\n".join([*lines, "    unreachable)"]))
    updated = INDIRECT.sub(lambda match: f"call $console_call_{match[1]}", text)
    return updated.rstrip()[:-1] + "\n" + "\n".join(adapters) + "\n)\n"
