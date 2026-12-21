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
CURVE_SOURCE = SOURCE.replace(b'id = "pier"',
    b'camera_keys = [{ t = 0.0, offset = [3.0, 3.0, 10.0] }, { t = 2.0, offset = [2.0, 4.0, 11.0] }]\nid = "pier"')
ANIMATION = "Assets/MagsCameraAction.anim"
MOTION_SOURCE = SOURCE + (
    b'animations = [{ target = "Lantern", clip = "Assets/MagsCameraAction.anim", '
    b'at = 0.40000001, duration = 0.60 }] # keep my notes\n')
PACKAGE = (BRIDGE + "Commands/CutsceneCameraRead.cs", BRIDGE + "Commands/CutsceneProvenance.cs",
           BRIDGE + "Commands/CutsceneCueRead.cs")


def document(cue, curve, motion=False):
    need(sum((cue, curve, motion)) <= 1, "Choose only one camera fixture")
    return CUE_SOURCE if cue else CURVE_SOURCE if curve else MOTION_SOURCE if motion else SOURCE


def request(cue=False, curve=False, motion=False):
    need(sum((cue, curve, motion)) <= 1, "Choose only one camera fixture")
    # Same small plan as the production Rust planner. The native driver
    # independently computes the digest from SOURCE before touching the UI.
    camera = dict(preset="wide", fov=50.0, space="subject", subject="Lantern", lookAt=None,
                  lookHeight=1.0, lookForward=False, follow=False,
                  keys=[dict(t=t, offset=[0.0, 2.5, 10.0]) for t in (0.0, 2.0)])
    if curve:
        camera["keys"] = [dict(t=0.0, offset=[3.0, 3.0, 10.0]), dict(t=2.0, offset=[2.0, 4.0, 11.0])]
    shot = dict(id="pier", index=0, start=0.0, end=2.0, clipStart=0.0, blendIn=0.0,
                camera=camera, description="")
    plan = dict(version=1, name=NAME, title=NAME, scene=SCENE, duration=2.0, letterbox=0.0,
                assetDir=FOLDER, timelinePath=TIMELINE, signalsDir=FOLDER + "/Signals",
                rootName="Cutscene_" + NAME, shots=[shot], audio=[], animations=[], signals=[],
                fadeKeys=[], warnings=[])
    if cue:
        plan["audio"] = [dict(time=0.3, path="Assets/MagsPierCues/Reply.wav", line="reply", shot="pier")]
        plan["signals"] = [dict(time=0.3, name="Line.reply", kind="line", target=None, trigger=None, shot="pier")]
    if motion:
        plan["animations"] = [dict(time=0.4, target="Lantern", clip=ANIMATION, duration=0.6, shot="pier")]
    sha = encoded_hash(json.dumps(plan, sort_keys=True, separators=(",", ":")))
    return json.dumps(dict(plan=plan, planSha256=sha, save=True), separators=(",", ":"))


def originals(root):
    result = inputs(root)
    for rel in PACKAGE:
        sha = digest(checked(root, rel))
        need(sha == digest(BUNDLE / rel), "Use the current camera readback bridge")
        result.append(sha)
    return result


def prepare(root, cue=False, curve=False, motion=False, motion_parts=False, cue_pair=False):
    need(not cue_pair or cue, "Split timing requires the dialogue fixture")
    need(not motion_parts or motion, "Partial timing requires the animation fixture")
    source = document(cue, curve, motion)
    before = originals(root)
    if cue:
        # The prepared North Pier clone owns this source. Never replace it.
        reply = checked(root, "Assets/MagsPierCues/Reply.wav")
        need(reply.stat().st_size == 72044, "Use the seeded North Pier reply clip")
        with wave.open(str(reply), "rb") as wav:
            need((wav.getnchannels(), wav.getsampwidth(), wav.getframerate(), wav.getnframes())
                 == (1, 2, 48000, 36000), "Wrong reply sample format or duration")
    if motion:
        fresh(root, ANIMATION)
        fresh(root, ANIMATION + ".meta")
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
                  script=digest(code), cue=cue, curve=curve, motion=motion, motionParts=motion_parts,
                  request=encoded_hash(request(cue, curve, motion)), document=hashlib.sha256(source).hexdigest())
    if cue_pair:
        intent["cuePair"] = True
    work.mkdir(mode=0o700)
    for path, data in [(work/"prepared.json", json.dumps(intent).encode()),
                       (work/"request.json", request(cue, curve, motion).encode()), (root/DOCUMENT, source),
                       (root/INSTALL, code.read_bytes())]:
        with path.open("xb") as output:
            output.write(data)
    return intent["ticket"]


def verify(root, pid, changed=False, cue=False, curve=False, motion=False, motion_parts=False, cue_pair=False):
    need(not cue_pair or cue, "Split timing requires the dialogue fixture")
    need(not motion_parts or motion, "Partial timing requires the animation fixture")
    source = document(cue, curve, motion)
    def read(rel):
        path = checked(root, rel)
        need(path.is_file() and path.stat().st_size <= 16384, "Invalid lab receipt")
        return json.loads(path.read_text())
    work = checked(root, RECORD)
    intent = read(RECORD + "/prepared.json")
    ticket = intent["ticket"]
    need(intent.get("cue") is cue and intent.get("curve") is curve and intent.get("motion") is motion
         and intent.get("motionParts", False) is motion_parts and intent.get("cuePair", False) is cue_pair
         and type(pid) is int and pid > 0 and uuid.UUID(hex=ticket).hex == ticket
         and intent["rootHash"] == encoded_hash(root.as_posix()) and intent["hashes"] == originals(root)
         and intent["script"] == digest(checked(root, INSTALL)) == digest(HERE / Path(INSTALL).name)
         and intent["document"] == hashlib.sha256(source).hexdigest()
         and intent["request"] == digest(checked(work, "request.json")) == encoded_hash(request(cue, curve, motion))
         and checked(work, "issued").read_text() == ticket, "Camera source or ticket changed")
    ready = read(RECORD + "/ready.json")
    receipt = read(RECORD + "/changed.json") if changed else ready
    for row in [ready, receipt]:
        need(row["ticket"] == ticket and row["pid"] == pid and row["clean"] is True
             and row["sceneHash"] == digest(checked(root, SCENE)) and row["artistTrack"] is True
             and row["plan"] == json.loads(request(cue, curve, motion))["planSha256"], "Wrong camera fixture")
    need(receipt["timelineHash"] == digest(checked(root, TIMELINE)) and
         receipt["timelineMeta"] == digest(checked(root, TIMELINE + ".meta")) == ready["timelineMeta"]
         and ready["firstX"] == (0 if cue or motion else 3 if curve else 1)
         and receipt["firstX"] == (0 if cue or motion else 3 if changed or curve else 1),
         "Unexpected playable change or metadata rewrite")
    if motion:
        need(ready["motionMillis"] == 825 and receipt["motionMillis"] == (750 if changed else 825)
             and ready["startMillis"] == receipt["startMillis"] == (625 if motion_parts else 400)
             and ready["animationHash"] == receipt["animationHash"] == digest(checked(root, ANIMATION))
             and ready["animationMeta"] == receipt["animationMeta"] == digest(checked(root, ANIMATION+".meta")),
             "The motion start, duration, binding or original animation changed")
    if curve:
        need(ready["curveMode"] == "linear" and receipt["curveMode"] == ("hold" if changed else "linear")
             and ready["checkedAxes"] == receipt["checkedAxes"] == 3,
             "Expected the same position keys on all axes with a verified curve change")
    if cue:
        need(ready["voiceMillis"] == 625 and receipt["voiceMillis"] == (875 if changed else 625)
             and ready["markerMillis"] == receipt["markerMillis"] == (475 if cue_pair else 300),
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
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--cue", action="store_true")
    mode.add_argument("--cue-pair", action="store_true")
    mode.add_argument("--curve", action="store_true")
    mode.add_argument("--motion", action="store_true")
    mode.add_argument("--motion-parts", action="store_true")
    args = parser.parse_args()
    root = args.root.absolute()
    flags = dict(cue=args.cue or args.cue_pair, cue_pair=args.cue_pair, curve=args.curve, motion=args.motion or args.motion_parts, motion_parts=args.motion_parts)
    print(prepare(root, **flags) if args.action == "prepare" else json.dumps(verify(root, args.pid, **flags)))
