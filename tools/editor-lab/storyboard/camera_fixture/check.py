"""Prepare a one-use copy of a built North Pier clone. Never launch an Editor."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import time
import uuid
import wave

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from storyboard.actor_fixture.check import (BUNDLE, BRIDGE, checked, digest, encoded_hash,
                                            fresh, inputs, need)

RECORD = ".mags-camera-fixture"
INSTALL = "Assets/Editor/MagsCameraFixture.cs"
NAME = "MagsCameraImport"
SCENE = "Assets/" + NAME + ".unity"
FOLDER = "Assets/_Project/Cutscenes/" + NAME
TIMELINE = FOLDER + "/" + NAME + ".playable"
DOCUMENT = "Design/cutscenes/" + NAME + ".toml"
SOURCE = b'''# Preserve this note and the hand-authored track in Unity.
name = "MagsCameraImport"
scene = "Assets/MagsCameraImport.unity"

[[shot]]
id = "pier"
duration = 2.0
camera = "wide"
subject = "Lantern"
'''
CUE_SOURCE = SOURCE + b'dialogue = [{ line = "reply", at = 0.3, audio = "Assets/MagsPierCues/Reply.wav" }]\n'
PACKAGE = (BRIDGE + "Commands/CutsceneCameraRead.cs", BRIDGE + "Commands/CutsceneProvenance.cs",
           BRIDGE + "Commands/CutsceneCueRead.cs")


def request(cue=False):
    # Same small plan as the production Rust planner. The native driver
    # independently computes the digest from SOURCE before touching the UI.
    camera = dict(preset="wide", fov=50.0, space="subject", subject="Lantern", lookAt=None,
                  lookHeight=1.0, lookForward=False, follow=False,
                  keys=[dict(t=t, offset=[0.0, 2.5, 10.0]) for t in (0.0, 2.0)])
    shot = dict(id="pier", index=0, start=0.0, end=2.0, clipStart=0.0, blendIn=0.0,
                camera=camera, description="")
    plan = dict(version=1, name=NAME, title=NAME, scene=SCENE, duration=2.0, letterbox=0.0,
                assetDir=FOLDER, timelinePath=TIMELINE, signalsDir=FOLDER + "/Signals",
                rootName="Cutscene_" + NAME, shots=[shot], audio=[], animations=[], signals=[],
                fadeKeys=[], warnings=[])
    if cue:
        plan["audio"] = [dict(time=0.3, path="Assets/MagsPierCues/Reply.wav", line="reply", shot="pier")]
        plan["signals"] = [dict(time=0.3, name="Line.reply", kind="line", target=None, trigger=None, shot="pier")]
    sha = encoded_hash(json.dumps(plan, sort_keys=True, separators=(",", ":")))
    return json.dumps(dict(plan=plan, planSha256=sha, save=True), separators=(",", ":"))


def originals(root):
    result = inputs(root)
    for rel in PACKAGE:
        sha = digest(checked(root, rel))
        need(sha == digest(BUNDLE / rel), "Use the current camera readback bridge")
        result.append(sha)
    return result


def prepare(root, cue=False):
    source = CUE_SOURCE if cue else SOURCE
    before = originals(root)
    if cue:
        # The prepared North Pier clone owns this source. Never replace it.
        reply = checked(root, "Assets/MagsPierCues/Reply.wav")
        need(reply.stat().st_size == 72044, "Use the seeded North Pier reply clip")
        with wave.open(str(reply), "rb") as wav:
            need((wav.getnchannels(), wav.getsampwidth(), wav.getframerate(), wav.getnframes())
                 == (1, 2, 48000, 36000), "Wrong reply sample format or duration")
    for rel in (INSTALL, SCENE, FOLDER):
        fresh(root, rel)
        fresh(root, rel + ".meta")
    for rel in (DOCUMENT, "Temp/UnityLockfile", ".mags-workspace.json", "Library/AgentBridge/heartbeat.json"):
        fresh(root, rel)
    work = fresh(root, RECORD)
    need(checked(root, ".mags-disposable").stat().st_size == 0 and
         checked(root, "Assets/_Project/Cutscenes").is_dir(), "Unmarked Timeline lab")
    code = HERE / Path(INSTALL).name
    intent = dict(ticket=uuid.uuid4().hex, rootHash=encoded_hash(root.as_posix()), hashes=before,
                  script=digest(code), cue=cue, request=encoded_hash(request(cue)), document=hashlib.sha256(source).hexdigest())
    work.mkdir(mode=0o700)
    for path, data in [(work/"prepared.json", json.dumps(intent).encode()),
                       (work/"request.json", request(cue).encode()), (root/DOCUMENT, source),
                       (root/INSTALL, code.read_bytes())]:
        with path.open("xb") as output:
            output.write(data)
    return intent["ticket"]


def verify(root, pid, changed=False, cue=False):
    source = CUE_SOURCE if cue else SOURCE
    def read(rel):
        path = checked(root, rel)
        need(path.is_file() and path.stat().st_size <= 16384, "Invalid lab receipt")
        return json.loads(path.read_text())
    work = checked(root, RECORD)
    intent = read(RECORD + "/prepared.json")
    ticket = intent["ticket"]
    need(intent.get("cue") is cue and type(pid) is int and pid > 0 and uuid.UUID(hex=ticket).hex == ticket
         and intent["rootHash"] == encoded_hash(root.as_posix()) and intent["hashes"] == originals(root)
         and intent["script"] == digest(checked(root, INSTALL)) == digest(HERE / Path(INSTALL).name)
         and intent["document"] == hashlib.sha256(source).hexdigest()
         and intent["request"] == digest(checked(work, "request.json")) == encoded_hash(request(cue))
         and checked(work, "issued").read_text() == ticket, "Camera source or ticket changed")
    ready = read(RECORD + "/ready.json")
    receipt = read(RECORD + "/changed.json") if changed else ready
    for row in [ready, receipt]:
        need(row["ticket"] == ticket and row["pid"] == pid and row["clean"] is True
             and row["sceneHash"] == digest(checked(root, SCENE)) and row["artistTrack"] is True
             and row["plan"] == json.loads(request(cue))["planSha256"], "Wrong camera fixture")
    need(receipt["timelineHash"] == digest(checked(root, TIMELINE)) and
         receipt["timelineMeta"] == digest(checked(root, TIMELINE + ".meta")) == ready["timelineMeta"]
         and ready["firstX"] == (0 if cue else 1) and receipt["firstX"] == (0 if cue else 3 if changed else 1),
         "Unexpected playable change or metadata rewrite")
    if cue:
        need(ready["voiceMillis"] == 625 and receipt["voiceMillis"] == (875 if changed else 625)
             and ready["markerMillis"] == receipt["markerMillis"] == 300,
             "Expected the moved voice and an unchanged marker")
    if changed:
        need(checked(work, "advance").read_text() == ticket and
             ready["timelineHash"] != receipt["timelineHash"], "Second curve edit not verified")
    else:
        need(checked(root, DOCUMENT).read_bytes() == source, "Expected original script")
        for name in ("advance", "changed.json", "replay"):
            fresh(work, name)
    h = read("Library/AgentBridge/heartbeat.json")
    need(h["pid"] == pid and h["protocol"] == 1 and h["unityVersion"] == "6000.5.10f1"
         and Path(h["projectPath"]).resolve(strict=True) == root
         and -1000 < time.time_ns() // 1_000_000 - h["utcMs"] < 6000
         and all(h[k] is False for k in ("isCompiling", "isPlaying", "isUpdating"))
         and h["busyJobId"] is None, "Wrong, stale or busy Editor")
    return receipt


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "verify"])
    parser.add_argument("root", type=Path)
    parser.add_argument("--pid", type=int)
    parser.add_argument("--cue", action="store_true")
    args = parser.parse_args()
    root = args.root.absolute()
    print(prepare(root, cue=args.cue) if args.action == "prepare" else json.dumps(verify(root, args.pid, cue=args.cue)))
