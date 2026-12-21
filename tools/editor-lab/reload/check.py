"""Opt-in M03 EditMode proof on a fresh, private, never-reused 47-row clone.

The operator prepares the empty Library, opener, fixture and immutable parent
receipts first. This script never launches, saves or closes an Editor. See README.
"""
import argparse
import json
import os
from pathlib import Path
import re
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import foreground_menu as fg
from foreground_menu import read, sha, need, store
from probe import call

ASSEMBLY = "Mags.M03.Reload.Tests"
FILES = [ASSEMBLY + ".asmdef", "PreviewGestureReloadTests.cs"]
PREFIX = "m03-reload-"
OPENER = "04a1600de3791d15cdc25608aeae580d6f7ea3c79fe35ff96686d0cbe6de1055"
BRIDGE = "4576057243152dc9cb95bdd0e50ddea0163faa8137d51f43d152779ea5dd6f69"


def save(folder, name, value):
    store(folder, name, (json.dumps(value, indent=2) + "\n").encode())


def manifest(folder):
    result = {}
    for path in sorted(folder.rglob("*")):
        need(not path.is_symlink(), "Linked fixture files are unsupported")
        if path.is_file():
            result[path.relative_to(folder).as_posix()] = sha(read(path, 16*1024*1024))
    return result


def validate(root, installed):
    fg.guarded(root)
    need(__debug__ and re.fullmatch("m03-w-reload(?:-[a-z0-9]{1,18})?", root.parent.name)
         and not os.path.lexists(root.parent / ".git") and not os.path.lexists(root.parent / "closed.exit"),
         "Only a fresh marked W reload clone may be used")
    nonce = read(root / ".mags-foreground-open", 32)
    need(re.fullmatch(rb"[0-9a-f]{32}", nonce) and sha(read(root / fg.SCENE)) == fg.BASE
         and sha(read(root / "Assets/Editor/MagsForegroundOpen.cs")) == OPENER
         and read(root / ".mags-snap-geometry") == b"static-north-pier-v1", "Unknown cold-start fixture")
    fg.seal(root)
    package = Path("Packages/com.studio.agentbridge")
    original = manifest(HERE.parents[2] / "crates/studio-templates/bundle" / package)
    live = manifest(root / package)
    need(sha(json.dumps(original, sort_keys=True).encode()) == BRIDGE
         and all(live.get(key) == digest for key, digest in original.items())
         and all(installed and key.endswith(".meta") and (root / package / key[:-5]).exists()
                 for key in live.keys() - original.keys()), "Wrong or altered bridge")
    target = root / "Assets/MagsGestureReloadTests"
    if installed:
        need(all(read(target / f) == read(HERE / f) for f in FILES)
             and set(manifest(target)) <= set(FILES + [f + ".meta" for f in FILES]), "Fixture drift")
    return nonce


def install(root):
    validate(root, False)
    need(not any((root / "Library").iterdir()) and not os.path.lexists(root / "Temp")
         and not os.path.lexists(root.parent / "attached.pid")
         and not os.path.lexists(root / "Assets/MagsGestureReloadTests.meta"), "Only install before first open")
    target = root / "Assets/MagsGestureReloadTests"
    target.mkdir()
    for name in FILES:
        store(target, name, read(HERE / name))
    validate(root, True)
    save(root.parent, "reload-source.json", manifest(target))


def same_hash(value):
    return type(value) is str and re.fullmatch("[0-9a-f]{64}", value)


def validate_evidence(result, rotation, begin, end, pid, before, after, nonce):
    need(result["mode"] == "EditMode" and result["failures"] == []
         and all(type(result[k]) is int and result[k] == n
                 for k, n in (("passed", 2), ("failed", 0), ("skipped", 0), ("inconclusive", 0))),
         "Expected both EditMode tests and no other outcomes")
    need(re.fullmatch("[0-9a-f]{32}", before) and re.fullmatch("[0-9a-f]{32}", after) and before != after,
         "An actual bridge epoch change is required")
    ids = set()
    for row, epoch in ((rotation, before), (begin, before), (end, after)):
        need(type(row["pid"]) is int and row["pid"] == pid and row["nonceSha"] == sha(nonce)
             and row["epochSha"] == sha(epoch.encode()) and type(row["dirty"]) is bool
             and all(same_hash(row[k]) for k in ("domainSha", "targetSha", "siblingSha")),
             "Wrong process, challenge, domain, object or bridge identity")
        ids.update((row["targetSha"], row["siblingSha"]))
    need(len(ids) == 6 and rotation["domainSha"] == begin["domainSha"] != end["domainSha"]
         and same_hash(begin["tokenSha"]) and begin["tokenSha"] == end["tokenSha"]
         and type(begin["revision"]) is int and begin["revision"] > 0 and begin["dirty"] is end["dirty"]
         and end["heldAtReload"] is True and end["rejected"] is True,
         "Lost the original lease, reused a handle or accepted a stale release")
    need(rotation["angles"] == [0, 25, 0, 25] and all(type(x) is int for x in rotation["angles"])
         and all(type(x) in (int,float) and x == 0 for x in (rotation["otherAngle"], end["angle"], end["otherAngle"])),
         "Unexpected Transform history")


def idle_after_tests(root, pid):
    deadline = time.monotonic() + 75
    after = time.time_ns() // 1_000_000
    stamps = []
    while time.monotonic() < deadline:
        time.sleep(.25)
        path = root / "Library/AgentBridge/heartbeat.json"
        if not path.exists():
            stamps.clear()
            continue
        h = json.loads(read(path, 16384))
        need(h["protocol"] == 1 and h["pid"] == pid and h["unityVersion"] == "6000.5.10f1"
             and Path(h["projectPath"]).resolve(strict=True) == root and h["isPlaying"] is False,
             "Editor identity changed during tests")
        stamp = h["utcMs"]
        if (h["isCompiling"] or h["isUpdating"] or h["busyJobId"] or stamp <= after
                or not -500 <= time.time_ns() // 1_000_000 - stamp < 2500):
            stamps.clear()
        elif not stamps or stamp > stamps[-1]:
            if stamps and stamp - stamps[-1] >= 2500:
                stamps.clear()
            stamps.append(stamp)
            if len(stamps) >= 3:
                return stamps
    raise TimeoutError("No fresh idle Editor after the one test request. Do not replay.")


def execute(root, pid):
    nonce = validate(root, True)
    d, library = root.parent, root / "Library"
    need(pid > 0 and read(d / "attached.pid", 32).strip() == str(pid).encode()
         and read(library / "foreground-open", 128).decode("utf-8-sig") == f"{nonce.decode()} {pid}"
         and not list(library.glob(PREFIX + "*")) and not list(library.glob("foreground-*-*"))
         and not os.path.lexists(library / "fixture-asset-check"), "Unknown, armed or previously used clone")
    ready = json.loads(read(d / "ready.json"))
    peer = fg.Peer(root, pid)
    epoch = peer.epoch
    sources = fg.seal(root)
    need(ready["pid"] == pid and ready["epochSha"] == sha(epoch.encode()) and ready["rows"] == 47
         and ready["sources"] == sources, "Startup identity changed")
    start, tree, _ = peer.verify(0, False, chosen=False)
    need(start["selection"] is None and start["revision"] == ready["revision"], "Unexpected selection or edit")
    pre = fg.console(peer, d, "before")
    need(fg.seal(root) == sources and sha(read(root / fg.SCENE)) == fg.BASE, "Source changed before tests")
    store(library, PREFIX + "arm", nonce + f" {pid} {ready['epochSha']}".encode())
    # Exclusive job. No retry, including after a timeout or domain change.
    result = call(root, "run_tests", dict(mode="EditMode", assemblies=[ASSEMBLY], editorEpoch=epoch), timeout=325)
    save(d, "EditMode.json", result)
    stamps = idle_after_tests(root, pid)
    current = fg.Peer(root, pid)
    end, _, _ = current.verify(0, False, tree, chosen=False)
    post = fg.console(current, d, "after")
    need(end["selection"] is None and fg.seal(root) == sources and sha(read(root / fg.SCENE)) == fg.BASE,
         "Scene contents, hierarchy, selection or sources changed during tests")
    receipts = {}
    for kind in ("rotation", "began", "rejected"):
        value = json.loads(read(library / (PREFIX + kind + ".json"), 8192).decode("utf-8-sig"))
        receipts[kind] = value
    validate_evidence(result, *receipts.values(), pid, epoch, current.epoch, nonce)
    try:
        call(root, "editor_objects", dict(action="status", editorEpoch=epoch), timeout=7)
    except RuntimeError as failure:
        need(str(failure) == "Editor session changed. Refresh before continuing.", "Unexpected old-epoch response")
    else:
        raise ValueError("The old session remained reachable after reload")
    final, _, _ = current.verify(0, False, tree, chosen=False)
    fg.same(end, final)
    need(fg.seal(root) == sources and sha(read(root / fg.SCENE)) == fg.BASE, "Source changed after stale read")
    save(d, "verified.json", dict(testAssembly=ASSEMBLY, editorPid=pid, observations=receipts,
         oldEpochRejected=True, sceneSha=fg.BASE, sources=sources, rows=len(tree), heartbeats=stamps,
         result=result, consoleBefore=pre, consoleAfter=post))
    print("PASS two EditMode cases, retired token and IDs, old-epoch refusal, unchanged scene and 47 rows")
    return current


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["install", "test"])
    parser.add_argument("project", type=Path)
    parser.add_argument("--pid", type=int)
    args = parser.parse_args()
    root = args.project.absolute()
    if args.action == "install":
        install(root)
    else:
        need(args.pid, "Expected the exact attached PID")
        execute(root, args.pid)
