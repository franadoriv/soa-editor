#!/usr/bin/env python3
"""Download the Monaco editor (the editor of Visual Studio Code, MIT licence) for the Lua tab.

    python tools/soa-editor/fetch_monaco.py

Fetches the pinned npm package, checks it against the registry's SHA-512, and unpacks its `min/` build and
licence files into build/monaco/<version>/ (ignored). The editor serves those files to the web view it
places over a Lua document (src/monaco.rs); without them it uses its own text editor. Nothing is fetched
when the folder is already there.
"""

import base64
import hashlib
import io
import sys
import tarfile
import urllib.request
from pathlib import Path

VERSION = "0.52.2"
TARBALL = f"https://registry.npmjs.org/monaco-editor/-/monaco-editor-{VERSION}.tgz"
# the registry's dist.integrity for that version
INTEGRITY = "sha512-GEQWEZmfkOGLdd3XK8ryrfWz3AIP8YymVXiPHEdewrUq7mh0qrKrfHLNCXcbB6sTnMLnOZ3ztSiKcciFUkIJwQ=="

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "build" / "monaco" / VERSION


def main() -> int:
    if (OUT / "min" / "vs" / "loader.js").is_file():
        print(f"Monaco {VERSION} is in {OUT}")
        return 0
    print(f"downloading {TARBALL}")
    with urllib.request.urlopen(TARBALL, timeout=120) as r:
        data = r.read()
    algorithm, want = INTEGRITY.split("-", 1)
    got = base64.b64encode(hashlib.new(algorithm, data).digest()).decode()
    if got != want:
        print(f"error: {TARBALL} does not match its {algorithm} ({got})", file=sys.stderr)
        return 1
    count = 0
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        for member in tar.getmembers():
            name = member.name.removeprefix("package/")
            if not member.isfile() or not (name.startswith("min/") or name in ("LICENSE", "ThirdPartyNotices.txt")):
                continue
            target = (OUT / name).resolve()
            if OUT.resolve() not in target.parents:
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(tar.extractfile(member).read())
            count += 1
    print(f"Monaco {VERSION}: {count} files in {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
