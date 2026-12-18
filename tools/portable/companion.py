"""Stage and check the exact Windows/Linux Companion closure before cargo builds."""
import argparse
import hashlib
import json
from itertools import chain
import os
from pathlib import Path
import re
import shutil
import stat
import tempfile
import zipfile

NODE = "mags-node.exe" if os.name == "nt" else "mags-node"
MANIFEST = "AccountSync/manifest.json"
ENTRY = "AccountSync/clients/account-companion.mjs"
PICKUP = "AccountSync/clients/account-local.mjs"
LICENSE = "AccountSync/Node-LICENSE"
LIMIT = 320 * 1024 * 1024


def require(ok, why):
    if not ok:
        raise ValueError(why)


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as data:
        for chunk in iter(lambda: data.read(1 << 20), b""):
            sha.update(chunk)
    return sha.hexdigest()


def inventory(payload, pin, node):
    require(re.fullmatch("[0-9a-f]{64}", pin or "")
            and hashlib.sha256(payload).hexdigest() == pin, "Untrusted Companion manifest")
    files = json.loads(payload)
    require(isinstance(files, dict) and len(files) <= 2048 and {node, ENTRY, PICKUP, LICENSE} <= files.keys(),
            "Missing Companion runtime, sync or pickup entry, or license")
    # The release producer emits canonical, compact JSON. Also rejects duplicate keys.
    require(json.dumps(files, sort_keys=True, separators=(",", ":")).encode() == payload,
            "Noncanonical manifest")
    require(len({name.casefold() for name in files}) == len(files), "Ambiguous manifest names")
    for name, sha in files.items():
        if name not in (node, LICENSE):
            require(re.fullmatch(r"AccountSync/(?:clients|control|inventory|infra)/"
                                 r"(?:[a-zA-Z0-9_-]+/)*[a-zA-Z0-9_.-]+\.(?:mjs|json)", name)
                    and not name.endswith(".test.mjs"), "Unexpected file in Companion package")
        require(isinstance(sha, str) and re.fullmatch("[0-9a-f]{64}", sha), "Invalid digest")
    return files


def regular(path):
    meta = path.lstat()
    require(not (getattr(meta, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
            and not path.is_symlink(), "Links are forbidden in Companion packages")
    return meta


def verify(root, pin, *, node=NODE, offline=False):
    present = {p.name for p in root.iterdir()} & {"AccountSync", "mags-node", "mags-node.exe"}
    if offline and not pin and not present:
        return {}
    require(present == {node, "AccountSync"}, "Missing or mixed-platform Companion artifacts")
    require(stat.S_ISDIR(regular(root / "AccountSync").st_mode), "Invalid Companion folder")
    manifest = root / MANIFEST
    meta = regular(manifest)
    require(stat.S_ISREG(meta.st_mode) and meta.st_size < 500_000, "Invalid manifest")
    files = inventory(manifest.read_bytes(), pin, node)
    found = set()
    total = 0
    for path in chain([root / node], (root / "AccountSync").rglob("*")):
        meta = regular(path)
        if stat.S_ISDIR(meta.st_mode) or path == manifest:
            continue
        name = path.relative_to(root).as_posix()
        total += meta.st_size
        require(stat.S_ISREG(meta.st_mode) and meta.st_size <= 256 * 1024 * 1024
                and total <= LIMIT and name in files and digest(path) == files[name],
                f"Changed or unlisted Companion file: {name}")
        found.add(name)
    require(found == files.keys(), "Incomplete Companion package")
    return files


def archive(root, filename, node=NODE):
    manifest = root / MANIFEST
    require(regular(manifest).st_size < 500_000, "Invalid manifest")
    pin = digest(manifest)
    files = verify(root, pin, node=node)
    with zipfile.ZipFile(filename, "x", compression=zipfile.ZIP_DEFLATED) as z:
        for name in [MANIFEST, *files]:
            z.write(root / name, name)
    return pin


def stage(filename, root, pin, node=NODE):
    """Never extract a pathname supplied by the archive before checking the independent pin."""
    require(filename.stat().st_size <= LIMIT, "Oversized Companion archive")
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".adapter-", dir=root) as tmp, zipfile.ZipFile(filename) as z:
        entries = z.infolist()
        require(len(entries) <= 2049 and sum(e.file_size for e in entries) <= LIMIT
                and len(set(z.namelist())) == len(entries)
                and all(stat.S_IFMT(e.external_attr >> 16) in (0, stat.S_IFREG)
                        and e.orig_filename == e.filename for e in entries), "Unsafe archive")
        require(MANIFEST in z.namelist() and z.getinfo(MANIFEST).file_size < 500_000,
                "Missing Companion manifest")
        files = inventory(z.read(MANIFEST), pin, node)
        require(set(z.namelist()) == {MANIFEST, *files}, "Unexpected or missing files in archive")
        tmp = Path(tmp)
        for name in [MANIFEST, *files]:
            path = tmp / name
            path.parent.mkdir(parents=True, exist_ok=True)
            with z.open(name) as src, path.open("xb") as out:
                shutil.copyfileobj(src, out)
        (tmp / node).chmod(0o755)
        verify(tmp, pin, node=node)
        if any((root / name).exists() for name in ("AccountSync", "mags-node", "mags-node.exe")):
            verify(root, pin, node=node)  # idempotent, never overwrite another version
            return
        (tmp / "AccountSync").rename(root / "AccountSync")
        (tmp / node).rename(root / node)
    verify(root, pin, node=node)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("action", choices=("pack", "stage", "verify"))
    cli.add_argument("root", type=Path)
    cli.add_argument("--archive", type=Path)
    cli.add_argument("--offline", action="store_true", help="Allow a clean source-only build")
    args = cli.parse_args()
    expected = os.getenv("MAGS_COMPANION_DIGEST", "")
    if args.action != "verify" and not args.archive:
        cli.error("--archive is required")
    if args.action == "pack":
        print("MAGS_COMPANION_DIGEST=" + archive(args.root, args.archive))
    elif args.action == "stage":
        stage(args.archive, args.root, expected)
    else:
        verify(args.root, expected, offline=args.offline)
