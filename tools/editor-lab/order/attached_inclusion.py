"""One explicit, non-replayable inclusion test in an issued, disposable MagsOrderLab."""
import ctypes
import json
import os
from pathlib import Path
import re
import subprocess
import time

from inclusion import PATHS, CHECK, CHANGE
from prepare_inclusion import (CURRENT, HERE, ISSUED, ORIGINAL, PACKAGE, PREPARER, VERSION,
                               absent, digest, exact, hashes, need, package, read, sha, ticket)

UNITY = Path(f"/Applications/Unity/Hub/Editor/{VERSION}-arm64/Unity.app/Contents/MacOS/Unity")
SETTINGS = "ProjectSettings/EditorBuildSettings.asset"
REFUSAL = "The shared scene list changed or cannot be edited. Check it again."
STATUS = "editor_objects"
GUID = re.compile("[a-f0-9]{32}")


def exact_json(value, expected, why):
    # Equality of Python dicts alone would accept true for slot/index 1.
    need(digest(value) == digest(expected), why)


def scene_inventory(root):
    paths = {f"{p}{suffix}" for p in PATHS for suffix in ("", ".meta")}
    found = set()
    for i, p in enumerate((root/"Assets").rglob("*")):
        need(i < 256 and not p.is_symlink(), "Unexpected fixture content")
        if p.name.lower().endswith((".unity", ".unity.meta")):
            found.add(p.relative_to(root).as_posix())
    need(found == paths, "Expected exactly the three disposable scenes and their metadata")
    files = {p: read(root/p) for p in paths}
    proof = hashes(files)
    need(ORIGINAL.items() <= proof.items() and proof[PATHS[1]] == proof[PATHS[2]],
         "Original source changed or the disabled scene is not a Harbour copy")
    guids = []
    for path in PATHS:
        candidates = re.findall(rb"(?m)^guid: ([0-9a-f]{32})\r?$", files[path+".meta"])
        need(len(candidates) == 1 and candidates[0] != b"0"*32, "Ambiguous scene metadata")
        guids.append(candidates[0].decode())
    need(len(set(guids)) == 3, "Duplicate scene GUID")
    return guids, proof


def profile(epoch, guids, enabled):
    # Newtonsoft Formatting.None hashes JSON in insertion order, including disabled slots.
    slots = [dict(slot=i, path=p, guid=guids[i], enabled=i != 1 or enabled, found=True, dirty=False)
             for i, p in enumerate(PATHS)]
    def stamp(value):
        return sha(json.dumps(value, separators=(",", ":")).encode())
    return dict(schema=1, epoch=epoch, target="macos", module=True, host=True,
                orderStamp=stamp([epoch, "", *[[r["enabled"], r["path"], r["guid"], r["guid"]] for r in slots]]),
                sceneInventory=dict(schema=1, stamp=stamp(["inclusion-v1", epoch, "macos", "", "", slots]),
                                    blocked=None, slots=slots),
                disabled=int(not enabled),
                scenes=[dict(index=j, path=r["path"], found=True, dirty=False)
                        for j, r in enumerate(s for s in slots if s["enabled"])])


def owner(value, root, pid):
    need(type(value["pid"]) is int and value["pid"] == pid and value["projectPath"] == str(root)
         and value["unityVersion"] == VERSION and value["isPlaying"] is False, "Wrong attached Editor")


def heartbeat(value, root, pid, now):
    owner(value, root, pid)
    need(type(value["protocol"]) is int and value["protocol"] == 1
         and value["isCompiling"] is False and value["isUpdating"] is False and value["busyJobId"] is None
         and type(value["utcMs"]) is int and -1000 <= now-value["utcMs"] < 5000, "Stale or busy Editor")


def executable(pid):
    # Darwin's proc_pidpath returns the executable without exposing other process arguments.
    path = ctypes.create_string_buffer(4096)
    proc = ctypes.CDLL("/usr/lib/libproc.dylib").proc_pidpath
    proc.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
    proc.restype = ctypes.c_int
    need(proc(pid, path, len(path)) > 0 and path.value == os.fsencode(UNITY),
         "Process is not the expected arm64 Unity Editor")


def issued(root, pid, bridge):
    exact(root, True)
    need(root.name == "Lab" and root.parents[1].name == "pass100" and absent(root/".git")
         and read(root/".mags-disposable") == read(root/".mags-build-order") == b""
         and read(root/".mags-snap-geometry") == b"static-north-pier-v1"
         and read(root/PREPARER) == read(HERE/"MagsOrderLab.cs")
         and sha(read(root/"Assets/Editor/PierLab.cs")) == "667ba7379abe90482f70544ea3dbce1cace6880842ab6e044064cff42e3794d2",
         "Expected an isolated issued North Pier copy")
    need(read(root/"Library/MagsOrderReady", 32) == str(pid).encode()
         and read(root.parent/"attached.pid", 32).strip() == str(pid).encode(), "Wrong issued PID")
    exact_json(json.loads(read(root/ISSUED, 4096)), ticket(root, bridge), "Wrong fixture, directory or bridge")


def exercise(epoch, guids, rpc, guard, record):
    """No catch-and-retry and no speculative rollback after an ambiguous receipt."""
    identity = dict(target="macos", editorEpoch=epoch)
    original, included = (profile(epoch, guids, v) for v in (False, True))
    scope = None

    def clean():
        nonlocal scope
        state = rpc(STATUS, dict(editorEpoch=epoch, action="status"))
        need(state["epoch"] == epoch and state["playing"] is False and state["dirty"] is False
             and state["activeScene"] == PATHS[0] and type(state["sceneDocuments"]) is int
             and state["sceneDocuments"] == 1 and GUID.fullmatch(state["sceneSet"])
             and scope in (None, state["sceneSet"]), "Changed Editor or scene scope")
        scope = state["sceneSet"]

    def check(name, expected):
        clean()
        observed = rpc(CHECK, identity)
        exact_json(observed, expected, "Fresh preflight differs from the exact reviewed scene list")
        settings = guard()
        record(name+"-readback", dict(profile=observed, sceneSet=scope, settingsSha256=settings))
        return settings

    initial = check("initial", original)
    positive = dict(identity, op="setEnabled", slot=1, guid=guids[1],
                    enabled=True, stamp=original["sceneInventory"]["stamp"])
    restore = dict(positive, enabled=False, stamp=included["sceneInventory"]["stamp"])
    # Both refusals request a real change. A no-op rejection is not evidence of stale protection.
    for action, args, refused, target in (
        ("include", positive, False, included),
        ("stale", dict(restore, stamp=positive["stamp"]), True, included),
        ("wrong-guid", dict(restore, guid=guids[2]), True, included),
        ("restore", restore, False, original),
    ):
        clean()
        guard()
        record(action+"-intent", args)
        try:
            result = rpc(CHANGE, args)
        except RuntimeError as error:
            if not refused or str(error) != REFUSAL:
                raise
            record(action+"-refusal", dict(error=REFUSAL))
        else:
            need(not refused, "Unity accepted an invalid inclusion review")
            exact_json(result, target, "Unexpected mutation receipt, stop and inspect the lab")
            record(action+"-receipt", result)
        final = check(action, target)
    clean()
    need(guard() == final == initial, "Build settings bytes were not restored")
    return dict(verified=True, writes=2, refused=2, automaticRetries=0, settingsSha256=initial,
                epoch=epoch, sceneSet=scope, sourceFilesUnchanged=True, sameStamp=True)


def run_inclusion(root, pid, call):
    need(__debug__ and type(pid) is int and 1 < pid < 2**31, "Run normally with a valid attached PID")
    bridge = digest(hashes(package(CURRENT)))
    issued(root, pid, bridge)
    executable(pid)
    subprocess.run(["/usr/bin/codesign", "--verify", str(UNITY)], check=True, timeout=60)
    guids, files = scene_inventory(root)
    proof = root.parent/"inclusion-proof"
    proof.mkdir(mode=0o700, exist_ok=False)

    def record(name, value):
        exact(proof, True)
        with (proof/(name+".json")).open("x") as f:
            json.dump(value, f, sort_keys=True, indent=2)
            f.flush()
            os.fsync(f.fileno())

    def guard():
        need(scene_inventory(root) == (guids, files) and digest(hashes(package(root/PACKAGE))) == bridge,
             "Unexpected change to fixture scenes, metadata or bridge")
        return sha(read(root/SETTINGS))

    def rpc(command, args):
        issued(root, pid, bridge)
        executable(pid)
        box = root/"Library/AgentBridge"
        for name in ("inbox", "outbox"):
            exact(box/name, True)
            need(not any((box/name).iterdir()), "Other or unacknowledged requests present")
        heartbeat(json.loads(read(box/"heartbeat.json")), root, pid, time.time_ns()//1_000_000)
        return call(root, command, args)

    guard()
    ping = rpc("ping", {})
    owner(ping, root, pid)
    need(GUID.fullmatch(ping["epoch"]) and type(ping["commands"]) is list
         and {CHECK, CHANGE, STATUS} <= set(ping["commands"]), "Missing command or Editor epoch")
    record("source", dict(pid=pid, epoch=ping["epoch"], unityVersion=VERSION, bridge=bridge, files=files))
    passed = exercise(ping["epoch"], guids, rpc, guard, record)
    record("passed", passed)
    print("PASS Unity included the disabled copy, refused stale and foreign reviews, and restored every slot")
