"""Prepare one closed Timeline clone and verify its local Animator fixture.

No Editor launch or bridge command. 'prepare' prints only the one-use ticket.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import time
import uuid

HERE = Path(__file__).resolve().parent
BUNDLE = HERE.parents[3] / "crates/studio-templates/bundle"
PLAN = "8fb41ac13cd3deb62ba0f5674e7efe05e10761c28bf56c04a5386b3da6c423e4"
NORTH = "Assets/North Pier.unity"
TIMELINE = "Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable"
BRIDGE = "Packages/com.studio.agentbridge/Editor/"
PACKAGE = (BRIDGE + "Commands/CutsceneAnimator.cs", BRIDGE + "Commands/CutsceneCommands.cs",
           BRIDGE + "Core/Bridge.cs")
INPUTS = (".mags-disposable", ".mags-timeline-issued", "Assets/Editor/PierLab.cs",
          NORTH, NORTH + ".meta", TIMELINE, TIMELINE + ".meta",
          "Design/cutscenes/MagsPierCues.toml", "Assets/MagsPierCues/Bell.wav",
          "Assets/MagsPierCues/Reply.wav", *PACKAGE)
RECORD = ".mags-actor-fixture"
SCRIPT = "Assets/Editor/MagsActorFixture.cs"
FOLDER = "Assets/MagsActorFixture"
SCENE = FOLDER + "/Beacon.unity"
CONTROLLER = FOLDER + "/Beacon.controller"
TARGET = "Pier/Beacon"


def need(ok, issue):
    if not ok:
        raise RuntimeError(issue)


def checked(root, rel):
    path = root / rel
    need(path.is_relative_to(root) and path.resolve() == path and not path.is_symlink(),
         "Linked or nonlocal fixture path")
    return path


def fresh(root, rel):
    path = checked(root, rel)
    need(not os.path.lexists(path), "Use a fresh, closed clone with no previous fixture or lock")
    return path


def digest(path):
    need(path.is_file() and path.stat().st_nlink == 1, "Expected an independent regular file")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def encoded_hash(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def inputs(root):
    need(root.is_absolute() and root.name == "Lab" and root.resolve(strict=True) == root
         and not os.path.lexists(root / ".git"), "Use an isolated physical clone named Lab")
    before = [digest(checked(root, rel)) for rel in INPUTS]
    need((root / ".mags-timeline-issued").read_text() == PLAN, "Different Timeline fixture")
    need(all(digest(root / name) == digest(BUNDLE / name) for name in PACKAGE),
         "The clone must already contain the matching Animator bridge")
    return before


def prepare(root, blends=False):
    need(type(blends) is bool, "Invalid blend fixture request")
    before = inputs(root)
    fresh(root, "Temp/UnityLockfile")
    heartbeat = checked(root, "Library/AgentBridge/heartbeat.json")
    need(not heartbeat.exists() or time.time() - heartbeat.stat().st_mtime > 120,
         "The copied Editor heartbeat is recent. Use a closed cacheless clone.")
    folder = fresh(root, RECORD)
    for rel in (FOLDER, SCRIPT):
        fresh(root, rel)
        fresh(root, rel + ".meta")
    code = HERE / Path(SCRIPT).name
    ticket = uuid.uuid4().hex
    intent = dict(ticket=ticket, rootHash=encoded_hash(root.as_posix()), hashes=before,
                  script=digest(code), blends=blends)
    folder.mkdir(mode=0o700)
    with (folder / "prepared.json").open("x", encoding="utf-8") as stream:
        json.dump(intent, stream)
    with (root / SCRIPT).open("xb") as stream:
        stream.write(code.read_bytes())
    return ticket


def verify(root, pid):
    before = inputs(root)
    need(type(pid) is int and pid > 0, "Expected the attached Unity PID")
    def load(rel):
        path = checked(root, rel)
        need(path.is_file() and path.stat().st_size <= 16384, "Missing or oversized receipt")
        return json.loads(path.read_text())
    intent = load(RECORD + "/prepared.json")
    result = load(RECORD + "/ready.json")
    ticket = intent["ticket"]
    blends = intent.get("blends", False)
    need(type(blends) is bool and result.get("blends", False) is blends,
         "Wrong blend fixture receipt")
    need(uuid.UUID(hex=ticket).hex == ticket and checked(root, RECORD + "/issued").read_text() == ticket
         and intent["rootHash"] == encoded_hash(root.as_posix()) and intent["hashes"] == before
         and intent["script"] == digest(checked(root, SCRIPT)) == digest(HERE / Path(SCRIPT).name),
         "Changed inputs or mismatched fixture ticket")
    need(result["ticket"] == ticket and result["pid"] == pid and result["scene"] == SCENE
         and result["target"] == TARGET and result["controller"] == CONTROLLER
         and result["clean"] is True and result["sceneHash"] == digest(checked(root, SCENE))
         and result["controllerHash"] == digest(checked(root, CONTROLLER)),
         "The exact saved controller and clean fixture scene were not verified")
    for rel in (FOLDER, SCENE, CONTROLLER):
        need(checked(root, rel + ".meta").is_file(), "Missing Unity asset metadata")
    heartbeat = load("Library/AgentBridge/heartbeat.json")
    need(heartbeat["pid"] == pid and heartbeat["protocol"] == 1 and heartbeat["unityVersion"] == "6000.5.10f1"
         and Path(heartbeat["projectPath"]).resolve(strict=True) == root
         and 0 <= time.time_ns() // 1_000_000 - heartbeat["utcMs"] < 6000
         and all(heartbeat[k] is False for k in ("isCompiling", "isPlaying", "isUpdating"))
         and heartbeat["busyJobId"] is None, "Wrong, stale or busy Editor")
    return dict(scope="saved fixture and fresh Editor heartbeat", pid=pid, blends=blends,
                request=dict(target=TARGET, scenePath=SCENE), inputsUnchanged=True,
                sceneHash=result["sceneHash"], controllerHash=result["controllerHash"])


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("action", choices=["prepare", "verify"])
    cli.add_argument("root", type=Path)
    cli.add_argument("--pid", type=int)
    cli.add_argument("--blends", action="store_true", help="Prepare the ordered blend replay variant")
    args = cli.parse_args()
    if args.blends and args.action != "prepare":
        cli.error("--blends is a preparation option")
    lab = args.root.absolute()
    if args.action == "prepare":
        print(prepare(lab, args.blends))
    else:
        print(json.dumps(verify(lab, args.pid)))
