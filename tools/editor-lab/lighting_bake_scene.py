"""Prepare an empty one-shot bake lab OR read an already attached Editor. Never launch Unity.

After prepare, explicitly initialize the fresh Lab in the foreground Editor with
-executeMethod MagsBakeStudyFixture.Create -magsBakeCreate one-new-scene.
That initializer creates the sole new scene once. Verify never starts or saves a bake.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import time

from lighting_bake import COMMAND, need
from probe import call

HERE = Path(__file__).resolve().parent
BUNDLE = HERE.parents[1] / "crates/studio-templates/bundle"
SCENE = "Assets/Bake Study.unity"
PIPELINE_DEFAULTS = ("Assets/DefaultVolumeProfile.asset", "Assets/UniversalRenderPipelineGlobalSettings.asset")
SEED = "MagsBakeStudyFixture.cs"
SOURCE = "Assets/Editor/" + SEED
FLAG = ".mags-bake-study"
ISSUED = "Library/MagsBakeStudyIssued"
READY = "Library/MagsBakeStudyReady.json"
STOP = "Library/MagsBakeStudyRead"
FINAL = "Library/MagsBakeStudyFinal.json"
VERIFIED = "Library/MagsBakeStudyVerified.json"
NATIVE_READ = "Library/MagsBakeStudyNativeRead"
NATIVE_FINAL = "Library/MagsBakeStudyNativeFinal.json"
NATIVE = "Library/MagsBakeStudyNative.json"
NATIVE_PROOF = "Library/MagsBakeStudyNativeVerified.json"
CLOSE = "Library/MagsBakeStudyClose"
CLOSING = "Library/MagsBakeStudyClosing.json"
PACKAGE = "Packages/com.studio.agentbridge/Editor/"
BRIDGE = ["Core/Bridge.cs", *["Commands/" + n + ".cs" for n in
          ["EditorSceneDocuments", "LightingCommands", "LightingReview", "LightingBakeReview", "LightingBakeGuards"]]]
STATUS = "lighting_bake_status"
PROFILES = {"Draft": (10., 512, 16, 64), "Medium": (20., 1024, 32, 256), "High": (40., 2048, 64, 512)}


def now():
    return time.time_ns() // 1_000_000


def valid_hex(value, size=32):
    return type(value) is str and len(value) == size and re.fullmatch("[0-9a-f]+", value) is not None


def checked(root, rel, maximum=1 << 20):
    path = root / rel
    need(path.resolve(strict=True) == path and path.is_relative_to(root) and path.is_file()
         and path.stat().st_nlink == 1 and path.stat().st_size <= maximum, "Linked or invalid fixture file")
    return path


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(root, rel, maximum=8192):
    return json.loads(checked(root, rel, maximum).read_bytes())


def fresh(path):
    need(path.is_absolute() and not os.path.lexists(path) and path.resolve() == path
         and path.parent.is_dir(), "Use a new folder inside a canonical local parent")
    for parent in path.parents:
        need(not any(os.path.lexists(parent / p) for p in (".git", ".mags-disposable", "ProjectSettings")),
             "Use an isolated parent outside a project or checkout")


def setup_pins(root):
    need(root.name == "Lab" and root.resolve(strict=True) == root and root.is_dir()
         and not os.path.lexists(root / ".git") and not os.path.lexists(root / ".mags-workspace.json")
         and checked(root, ".mags-disposable", 0).is_file()
         and checked(root, "ProjectSettings/ProjectVersion.txt", 2048).read_text().splitlines()[0]
         == "m_EditorVersion: 6000.5.10f1", "Wrong project or Editor")
    need(checked(root, SOURCE, 65536).read_bytes() == (HERE / "lighting-bake" / SEED).read_bytes()
         and checked(root, "Assets/Editor/PierLab.cs").read_bytes() == (HERE / "Editor/PierLab.cs").read_bytes(),
         "Loader does not match this source")
    for name in BRIDGE:
        need(checked(root, PACKAGE + name).read_bytes() == checked(BUNDLE, PACKAGE + name).read_bytes(),
             "AgentBridge changed or mismatched")


def prepare(root):
    fresh(root)
    need(root.name == "Lab", "Use a new Lab")
    subprocess.run([sys.executable, "-B", HERE / "create.py", root], timeout=60, check=True)
    with (root / SOURCE).open("xb") as stream:
        stream.write((HERE / "lighting-bake" / SEED).read_bytes())
    setup_pins(root)
    lease = dict(nonce=secrets.token_hex(16), root=sha(str(root).encode()),
                 source=sha(checked(root, SOURCE).read_bytes()), expires=now() + 3_600_000)
    with (root / FLAG).open("x") as stream:
        json.dump(lease, stream)
    return dict(prepared=True, editorLaunched=False, sceneCreated=False, leaseMinutes=60,
                explicitMethod="MagsBakeStudyFixture.Create", requiredFlag="-magsBakeCreate one-new-scene")


def launch(root, pid, active=True):
    setup_pins(root)
    lease = read(root, FLAG, 2048)
    need(type(pid) is int and pid > 0 and valid_hex(lease["nonce"]) and lease["root"] == sha(str(root).encode())
         and lease["source"] == sha(checked(root, SOURCE).read_bytes())
         and (not active or 0 < lease["expires"] - now() <= 3_600_000)
         and checked(root, ISSUED, 32).read_text() == lease["nonce"], "Expired, moved or unissued fixture")
    return lease


def identity(root, pid):
    lease = launch(root, pid)
    for name in ("inbox", "outbox"):
        directory = root / "Library/AgentBridge" / name
        need(directory.is_dir() and directory.resolve(strict=True) == directory, "Linked mailbox")
    h = read(root, "Library/AgentBridge/heartbeat.json", 16384)
    need(h["protocol"] == 1 and h["pid"] == pid and h["unityVersion"] == "6000.5.10f1"
         and Path(h["projectPath"]).resolve(strict=True) == root and -1000 < now() - h["utcMs"] < 5000
         and all(h[k] is False for k in ("isPlaying", "isCompiling", "isUpdating"))
         and h["busyJobId"] is None, "Wrong, busy or stale attached Editor")
    return lease


def assets(root):
    entries = {}
    size = 0
    for p in (root / "Assets").rglob("*"):
        need(not p.is_symlink() and len(entries) < 300, "Unexpected or linked fixture asset")
        name = p.relative_to(root).as_posix()
        if p.is_dir():
            need(name in ("Assets/Editor", "Assets/Tests", "Assets/PlayMode"), "New output folder")
            entries[name] = "folder"
        else:
            base = name.removesuffix(".meta")
            need(base == SCENE or base in PIPELINE_DEFAULTS or Path(base).suffix in (".cs", ".asmdef")
                 or base in ("Assets/Editor", "Assets/Tests", "Assets/PlayMode"), "Unexpected generated asset")
            if name != base:
                need((root / base).exists() and not (root / base).is_symlink(), "Orphan fixture metadata")
            if base in PIPELINE_DEFAULTS:
                checked(root, base + ".meta", 65536)
            data = checked(root, name).read_bytes()
            size += len(data)
            need(size < 32 * 1024 * 1024, "Oversized lab")
            entries[name] = sha(data)
    need(SCENE in entries and SCENE + ".meta" in entries
         and SCENE.removesuffix(".unity") + ".meta" not in entries, "Missing or occupied study scene")
    return entries


def witness(value, pid, nonce, files, first=None):
    need(value["nonce"] == nonce and value["pid"] == pid and value["scene"] == SCENE and valid_hex(value["guid"])
         and value["sceneHash"] == files[SCENE] and value["metaHash"] == files[SCENE + ".meta"]
         and valid_hex(value["fingerprint"], 64) and value["clean"] is True
         and value.get("initialLighting") in ("empty", "detached-unity-20201")
         and all(value[k] is False for k in ("running", "assigned", "hasData"))
         and all(type(value[k]) is int and value[k] == 0 for k in ("undos", "saves", "starts", "dirtyEvents")),
         "Changed scene, settings, lighting outputs, or observed Editor write")
    count = value["observations"]
    need(type(count) is int and (count == 0 if first is None else count > 0 and value == dict(first, observations=count)),
         "Missing or changed Editor observation")


def scene_state(snapshot, epoch):
    rows = snapshot["rows"]
    need(snapshot["activeScene"] == SCENE and snapshot["epoch"] == epoch and snapshot["playing"] is False
         and snapshot["limited"] is False and snapshot["dirty"] is False and valid_hex(snapshot["sceneSet"])
         and type(snapshot["revision"]) is int and len(rows) == 3 and len({r["id"] for r in rows}) == 3
         and {r["name"] for r in rows} == {"GI receiver", "Study sun", "Main Camera"}
         and all(r["depth"] == 0 and r["prefab"] is False and r["scene"] == SCENE
                 and r["id"].startswith("GlobalObjectId_") for r in rows), "Wrong, dirty or incomplete study scene")
    return {k: snapshot[k] for k in ("selection", "sceneSet", "revision", "rows")}


def revision(epoch, state, ready, files):
    def fingerprint(data):
        return sha(json.dumps(data, sort_keys=True, separators=(",", ":"), allow_nan=False).encode())
    return dict(epoch=epoch, pid=ready["pid"], nonce=ready["nonce"], scene=ready["sceneHash"],
                revision=state["revision"], scope=state["sceneSet"], snapshot=fingerprint(state),
                assets=fingerprint(files))


def publish(root, rel, text):
    # Link the complete file into place once. A conflicting or uncertain
    # request can never be overwritten or republished by this helper.
    path = root / rel
    tmp = path.with_name(path.name + ".tmp")
    need(path.parent.resolve(strict=True) == root / "Library"
         and not os.path.lexists(path) and not os.path.lexists(tmp), "Reused request or linked Library")
    with tmp.open("x") as stream:
        stream.write(text)
    os.link(tmp, path)
    tmp.unlink()


def preset(mode, quality):
    res, size, direct, indirect = PROFILES[quality]
    return dict(mode=mode.lower(), lightBakeType=mode, mixedBakeMode="Shadowmask", bakedGI=True,
                lightmapResolution=res, lightmapMaxSize=size, directSampleCount=direct, indirectSampleCount=indirect)


def check_review(value, plan, epoch, ready, scope, tickets, dependency):
    ticket = value["ticket"]
    need(valid_hex(ticket) and ticket not in tickets and value["scene"] == SCENE
         and value["epoch"] == epoch and value["scope"] == scope and value["guid"] == ready["guid"]
         and value["file"] == ready["sceneHash"] and value["copiesSettings"] is False
         and value["plan"] == plan and value["plan"]["bakedGI"] is True and value["blocker"] == ""
         and all(type(value[k]) is int and value[k] == 1 for k in ("giStatic", "lightsChanged"))
         and value["settings"] == f"Assets/MAGS-{ticket}.lighting" and value["output"] == "Assets/Bake Study"
         and valid_hex(value["dependency"]) and dependency in (None, value["dependency"]),
         "Blocked, stale, duplicated or unexpected bake review")
    tickets.add(ticket)
    return value["dependency"]


def verify(root, pid, out):
    need(__debug__, "Run with normal Python checks")
    fresh(out)
    lease = identity(root, pid)
    need(not out.is_relative_to(root) and not any(os.path.lexists(root / p) for p in (STOP, FINAL, VERIFIED, NATIVE, CLOSE, CLOSING)),
         "Use a new one-shot lab and separate evidence folder")
    files = assets(root)
    ready = read(root, READY)
    witness(ready, pid, lease["nonce"], files)
    out.mkdir(mode=0o700)
    calls = []

    def send(name, args):
        # Lock down the only possible request shapes, including the legacy
        # non-mutating status command. A valid start payload cannot pass here.
        need((name == "ping" and not args) or
             (name == STATUS and set(args) == {"editorEpoch"}) or
             (name == "editor_objects" and args.get("action") == "snapshot" and set(args) == {"action", "editorEpoch"}) or
             (name == COMMAND and args.get("op") == "review" and set(args) == {"op", "editorEpoch", "plan"}),
             "Unexpected or mutating request")
        need(identity(root, pid) == lease and assets(root) == files, "Fixture changed before a read")
        calls.append(name)
        return call(root, name, args, timeout=30)

    ping = send("ping", {})
    epoch = ping["epoch"]
    need(valid_hex(epoch) and ping["pid"] == pid and ping["unityVersion"] == "6000.5.10f1"
         and Path(ping["projectPath"]).resolve(strict=True) == root and ping["isPlaying"] is False
         and {COMMAND, STATUS, "editor_objects"} <= set(ping["commands"]), "Missing reviewed-bake capability")

    def state():
        need(send(STATUS, dict(editorEpoch=epoch))["running"] is False, "An unexpected bake started")
        return scene_state(send("editor_objects", dict(action="snapshot", editorEpoch=epoch)), epoch)

    before = state()
    tickets, dependency, plans = set(), None, []
    for mode in ("Mixed", "Baked"):
        for quality in PROFILES:
            plan = preset(mode, quality)
            review = send(COMMAND, dict(editorEpoch=epoch, op="review", plan=plan))
            dependency = check_review(review, plan, epoch, ready, before["sceneSet"], tickets, dependency)
            plans.append(dict(mode=mode, quality=quality, settings=plan))
    need(state() == before and assets(root) == files, "A review changed the scene, selection, revision or files")
    publish(root, STOP, lease["nonce"])
    end = time.monotonic() + 12
    while not (root / FINAL).is_file() and time.monotonic() < end:
        time.sleep(.08)
    time.sleep(.15)
    after = read(root, FINAL)
    witness(after, pid, lease["nonce"], files, ready)
    need(identity(root, pid) == lease and assets(root) == files, "Late project, scene or output change")
    proof = dict(scope="attached first-bake review only", editorPid=pid, scene=SCENE,
                 sceneSha256=ready["sceneHash"], metaSha256=ready["metaHash"], fingerprint=ready["fingerprint"],
                 sceneFilesUnchanged=True, checkedAssets=len(files), observations=after["observations"],
                 initialLighting=ready["initialLighting"], settingsAssigned=False, reviewSaves=0, reviewUndos=0, dirtyEvents=0, bakesStarted=0,
                 verifiedBakeOutput=False, uniqueReviews=len(tickets), giMeshes=1, lightsChangedByPlan=1,
                 plans=plans, calls=calls)
    with (out / "verified.json").open("x") as stream:
        json.dump(proof, stream, indent=2)
    publish(root, VERIFIED, json.dumps(revision(epoch, before, ready, files)))
    return proof


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="op", required=True)
    commands.add_parser("prepare").add_argument("root", type=Path)
    verify_parser = commands.add_parser("verify")
    verify_parser.add_argument("root", type=Path)
    verify_parser.add_argument("--pid", type=int, required=True)
    verify_parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(prepare(args.root.absolute()) if args.op == "prepare"
                     else verify(args.root.absolute(), args.pid, args.out.absolute())))
