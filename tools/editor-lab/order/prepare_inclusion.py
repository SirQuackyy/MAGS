"""Audit a closed flight99 source or copy it into a NEW local order lab. Never launches Unity."""
import argparse
import hashlib
import json
from pathlib import Path
import stat

HERE = Path(__file__).resolve().parent
PACKAGE = Path("Packages/com.studio.agentbridge")
CURRENT = HERE.parents[2] / "crates/studio-templates/bundle" / PACKAGE
PREPARER = "Assets/Editor/MagsOrderLab.cs"
ISSUED = ".mags-order-inclusion.json"
# Exact two-scene source plus metadata, rendering assets, scripts, packages and settings.
# Exclude historic QA suites and optional Editor startup observers from the new project.
SOURCE = "376cd152de7fdae1d633c3acb3b0d1ce6391807f4445d9965e9cc9c6ea67e38e"
ORIGINAL = {
    "Assets/North Pier.unity": "e6e384f3e86a0ab5cf4ba704d3be15450aa3b65d886747ca0a236fce9c9fffad",
    "Assets/North Pier.unity.meta": "e9cf00b5fc078bed3dea318e9dc1fae9c47212014c9a38b91acd6ca91d2c72ed",
    "Assets/Harbour.unity": "2dab5017419a2ee28505c5594da8f22a492895f3ae30dd8afc70a6a0c52ddc1a",
    "Assets/Harbour.unity.meta": "5bbac60c0b7530162c583dcc507faeba9ae6f15fdca7ae2f0f25352a57377af6",
}
VERSION = "6000.5.10f1"


def need(value, message):
    if not value:
        raise ValueError(message)


def exact(path, folder=False):
    mode = path.lstat().st_mode
    need((stat.S_ISDIR(mode) if folder else stat.S_ISREG(mode)) and path.resolve(strict=True) == path,
         "Expected an unlinked local fixture path")


def absent(path):
    return not path.exists() and not path.is_symlink()


def read(path, limit=1024**2):
    exact(path)
    before = path.stat()
    need(before.st_nlink == 1 and before.st_size <= limit, "Unexpected link count or input size")
    with path.open("rb") as f:
        data = f.read(limit+1)
    after = path.lstat()
    need(len(data) == before.st_size and
         (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns) ==
         (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns),
         "Fixture changed while being read")
    return data


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest(items):
    return sha(json.dumps(items, sort_keys=True, separators=(",", ":")).encode())


def package(root):
    exact(root, True)
    files = {}
    for p in root.rglob("*"):
        need(not p.is_symlink(), "Unexpected link in AgentBridge")
        if not p.is_dir() and p.suffix != ".meta":
            need(len(files) < 512, "Unexpected AgentBridge file count")
            files[p.relative_to(root).as_posix()] = read(p)
    need({"Editor/Commands/BuildSceneInclusion.cs", "Editor/Commands/BuildPlayerCommand.cs",
          "Editor/Core/Bridge.cs", "package.json"}.issubset(files), "AgentBridge lacks scene inclusion")
    return files


def hashes(files):
    return {name: sha(data) for name, data in files.items()}


def ticket(root, package_digest):
    st = root.stat()
    return dict(schema=1, source=SOURCE, device=st.st_dev, inode=st.st_ino,
                preparer=sha(read(HERE/"MagsOrderLab.cs")), bridge=package_digest)


def source_files(root):
    exact(root, True)
    need(root.name == "Lab" and root.parent.name == "flight99" and root.parents[1].name == "pass97" and
         read(root.parent/"closed.exit", 32).strip() == b"0" and
         all(absent(root/p) for p in (".git", "Temp/UnityLockfile", "Library/MagsOrderReady",
                                       ".mags-build-order", "Assets/MagsDisabled.unity", PREPARER)),
         "Expected the original closed flight99 disposable copy")
    for rel in ("Assets", "Assets/Editor", "ProjectSettings", "Packages"):
        exact(root/rel, True)
    sources = [p for p in (root/"Assets").iterdir() if p.name not in
               ("Tests", "Tests.meta", "PlayMode", "PlayMode.meta", "Editor")]
    sources.extend((root/"ProjectSettings").iterdir())
    sources.extend(root/p for p in (".mags-disposable", ".mags-snap-geometry", "Assets/Editor/PierLab.cs",
                                     "Assets/Editor/PierLab.cs.meta", "Packages/manifest.json", "Packages/packages-lock.json"))
    need(len(sources) == 57, "Unexpected original layout")
    files = {p.relative_to(root).as_posix(): read(p) for p in sources}
    proof = hashes(files)
    need(digest(proof) == SOURCE and ORIGINAL.items() <= proof.items(), "The approved source changed")
    return files


def prepare(source, out=None):
    payload = source_files(source)
    bridge = package(CURRENT)
    bridge_digest = digest(hashes(bridge))
    if out is not None:
        exact(out.parent, True)
        need(absent(out) and out.parent == source.parents[2]/"pass100" and out.name not in ("", ".", ".."),
             "Choose a new direct child of the private pass100 evidence directory")
        out.mkdir(mode=0o700, exist_ok=False)
        root = out/"Lab"
        root.mkdir(mode=0o700)
        copies = {**payload, PREPARER: read(HERE/"MagsOrderLab.cs"),
                  **{(PACKAGE/name).as_posix(): data for name, data in bridge.items()}}
        for name, data in copies.items():
            path = root/name
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with path.open("xb") as f:
                f.write(data)
            need(read(path) == data, "Incomplete fixture copy")
        need(source_files(source) == payload and package(root/PACKAGE) == bridge, "Changed copy or source")
        with (root/ISSUED).open("x") as f:
            json.dump(ticket(root, bridge_digest), f)
        (root/".mags-build-order").touch(mode=0o600, exist_ok=False)
    return dict(prepared=out is not None, inputCount=len(payload), source=SOURCE, bridge=bridge_digest,
                copyBytes=sum(map(len, payload.values()))+sum(map(len, bridge.values())))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Canonical path to pass97/flight99/Lab")
    parser.add_argument("--output", type=Path, help="New pass100 folder. Omit for a read-only audit")
    args = parser.parse_args()
    print(json.dumps(prepare(args.source, args.output)))
