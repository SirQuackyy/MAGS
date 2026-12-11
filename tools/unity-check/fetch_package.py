#!/usr/bin/env python3
"""Download one Unity registry package and unpack its sources for static checks.

    python3 tools/unity-check/fetch_package.py com.unity.multiplayer.tools 2.2.13 build/pkgs

Writes <dest>/<name>/package/... (the tarball layout). The tarball's SHA-1 is checked
against the registry metadata; members are extracted as plain data (no links, no paths
outside <dest>) and nothing from the package is executed.
"""

from __future__ import annotations

import hashlib
import json
import sys
import tarfile
import urllib.request
from pathlib import Path


def main() -> int:
    if len(sys.argv) != 4:
        print(__doc__)
        return 2
    name, version, dest = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    with urllib.request.urlopen(f"https://packages.unity.com/{name}", timeout=60) as r:
        meta = json.load(r)
    info = meta.get("versions", {}).get(version)
    if not info:
        print(f"{name}@{version} is not on packages.unity.com")
        return 1
    with urllib.request.urlopen(info["dist"]["tarball"], timeout=300) as r:
        data = r.read()
    want = info["dist"].get("shasum")
    if not want or hashlib.sha1(data).hexdigest() != want:
        print(f"{name}@{version}: tarball SHA-1 mismatch")
        return 1
    out = (dest / name).resolve()
    out.mkdir(parents=True, exist_ok=True)
    tgz = dest / f"{name}-{version}.tgz"
    tgz.write_bytes(data)
    with tarfile.open(tgz) as tf:
        for m in tf.getmembers():
            target = (out / m.name).resolve()
            if not str(target).startswith(str(out)) or not (m.isfile() or m.isdir()):
                continue
            if m.isdir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            fh = tf.extractfile(m)
            if fh is not None:
                target.write_bytes(fh.read())
    print(f"{name}@{version} → {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
