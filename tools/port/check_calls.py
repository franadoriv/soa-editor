#!/usr/bin/env python3
"""Report calls that do not give the callee what its definition takes (run after tools/port/build.py).

    python3 tools/port/check_calls.py [--all]

The matching build cannot see this kind of error in a function that does not match yet: the sources
declare the functions of other units locally, so a draft can call a function with fewer arguments than
it takes and still compile. On the console the missing argument is whatever its register held; in the
port it is zero (tools/port/becc.py). Either way the call is wrong and the source needs the original's
argument.

Reads the LLVM IR the port build keeps (build/port/obj/*/*.ll) and its table of definitions
(build/port/gen/signatures.txt). Arguments are counted the way the console passes them: integers and
pointers in one set of registers, floats in another, so f(p, x, n) for f(p, n, x) is not an error (becc
reorders it). Reported: a call that lacks an integer or a floating-point argument the definition has,
and a 64-bit integer against anything else. --all adds calls with arguments the definition does not
take, harmless at run time but usually a wrong declaration too.
"""

import argparse
import collections
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import becc  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
OBJ = ROOT / "build" / "port" / "obj"


def calls_of(path, table):
    """Yield (function the call is in, callee, [argument types], signature) for direct calls."""
    inside, local = "?", {}
    lines = path.read_text(encoding="utf-8").split("\n")
    types = becc.Types(lines)
    for line in lines:  # a unit's static functions shadow the table
        if line.startswith("define "):
            found = becc.definition_signature(line, types)
            if found and found[1]:
                local[found[0]] = found[2:]
    for line in lines:
        if line.startswith("define "):
            match = becc.DEFINE.match(line)
            inside = match.group(2)[1:] if match else "?"
            continue
        if "call " not in line or "@" not in line:
            continue
        match = becc.CALL.match(line)
        if not match:
            continue
        rest = match.group(4)
        at = becc.find_top(rest, "@")
        name = becc.GLOBAL.match(rest, at) if at >= 0 else None
        if not name or not rest.startswith("(", name.end()):
            continue
        callee = name.group(0)[1:].strip('"')
        signature = local.get(callee) or table.get(callee)
        if not signature:
            continue
        end = becc.balanced_end(rest, name.end())
        try:
            kinds = [becc.type_text(becc.parse_type(argument, 0)[0])
                     for argument in becc.split_top(rest[name.end() + 1:end - 1])]
        except becc.Unsupported:
            continue
        yield inside, callee, kinds, signature


def problem_of(kinds, parameters, variadic, everything):
    bases = [parameter.split(".")[0] for parameter in parameters]
    have, want = [becc.REGISTER.get(kind) for kind in kinds], [becc.REGISTER.get(base) for base in bases]
    if variadic or None in have or None in want:  # compare place by place
        if len(kinds) < len(bases):
            return "passes %d of %d arguments" % (len(kinds), len(bases))
        for index, (a, b) in enumerate(zip(have, want)):
            if a != b:
                return "argument %d is %s, the parameter is %s" % (index + 1, kinds[index], bases[index])
        return None
    lacking = []
    for kind, word in (("g", "integer or pointer"), ("f", "floating-point")):
        short = want.count(kind) - have.count(kind)
        if short > 0:
            lacking.append("%d %s" % (short, word))
    if lacking:
        return "lacks %s argument(s): passes (%s)" % (" and ".join(lacking), ", ".join(kinds))
    if everything and len(kinds) > len(bases):
        return "passes %d arguments, the definition takes %d" % (len(kinds), len(bases))
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--all", action="store_true", help="also report arguments the definition does not take")
    args = parser.parse_args()
    table = becc.read_signatures(ROOT / "build" / "port" / "gen" / "signatures.txt")
    found = collections.defaultdict(set)
    for path in sorted(OBJ.glob("*/*.ll")):
        if path.name.endswith(".be.ll"):
            continue
        unit = "%s/%s" % (path.parent.name, path.stem)
        for inside, callee, kinds, (_, parameters, variadic) in calls_of(path, table):
            problem = problem_of(kinds, parameters, variadic, args.all)
            if problem:
                found[callee].add("%s, %s: %s" % (unit, inside, problem))
    for callee in sorted(found):
        _, parameters, variadic = table.get(callee, ("?", ["?"], False))
        print("%s(%s%s)" % (callee, ", ".join(p.split(".")[0] for p in parameters), ", ..." if variadic else ""))
        for line in sorted(found[callee]):
            print("    " + line)
    print("%d functions are called without an argument they take, at %d places"
          % (len(found), sum(len(lines) for lines in found.values())))
    return 0


if __name__ == "__main__":
    sys.exit(main())
