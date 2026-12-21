"""Build once and independently inspect the saved fixture through protocol 1.

Use on an isolated North Pier clone with the Timeline package. Preparation runs
with the Editor closed. No network, package installation or Editor launch.
"""
import argparse
import hashlib
import io
import json
import math
from pathlib import Path
import struct
import sys
import time
import wave

from PIL import Image, ImageStat

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from probe import call

NAME = "MagsPierCues"
SCENE = "Assets/North Pier.unity"
SOURCE = f"Design/cutscenes/{NAME}.toml"
MEDIA = f"Assets/{NAME}"
DEST = f"Assets/_Project/Cutscenes/{NAME}"
TIMELINE = f"{DEST}/{NAME}.playable"
STAMP = ".mags-timeline-issued"
PLAN_DIGEST = "8fb41ac13cd3deb62ba0f5674e7efe05e10761c28bf56c04a5386b3da6c423e4"


def need(ok, message):
    if not ok:
        raise RuntimeError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def checked(root, relative):
    path = root / relative
    need(path.resolve() == path and path.is_relative_to(root), "Linked or nonlocal lab path")
    return path


def encode(hz, length, tone):
    output = io.BytesIO()
    with wave.open(output, "wb") as wav:
        wav.setparams((1, 2, hz, 0, "NONE", "not compressed"))
        wav.writeframes(b"".join(struct.pack("<h", int(3000 * math.sin(2 * math.pi * tone * i / hz)))
                                 for i in range(round(length * hz))))
    return output.getvalue()


def fixtures():
    data = {SOURCE: (HERE / f"{NAME}.toml").read_bytes(),
            f"{MEDIA}/Bell.wav": encode(44100, 1, 440),
            f"{MEDIA}/Reply.wav": encode(48000, .75, 550)}
    for name in ["TimelineReadbackTests.cs", "Pier.Timeline.Tests.asmdef"]:
        data[f"{MEDIA}/Editor/{name}"] = (HERE / "readback" / name).read_bytes()
    return data


def validate(root, plan_file):
    need(checked(root, ".mags-disposable").is_file() and checked(root, SCENE).is_file(),
         "A marked North Pier clone is required")
    deps = json.loads(checked(root, "Packages/manifest.json").read_text())["dependencies"]
    need("com.unity.timeline" in deps, "Install Timeline in this disposable copy before preparation")
    request = json.loads(plan_file.read_text())
    need(sha(json.dumps(request, sort_keys=True).encode()) == PLAN_DIGEST,
         "Generate this exact fixture with the pier_timeline example")
    for name in [DEST, STAMP, "Library/AgentBridge", "Library/AgentBridge/inbox",
                 "Library/AgentBridge/outbox", "Library/AgentBridge/shots"]:
        checked(root, name)
    return request


def prepare(root):
    need(not checked(root, "Temp/UnityLockfile").exists(), "Close the lab before preparation")
    data = fixtures()
    for name in [MEDIA, DEST, STAMP, *data]:
        path = checked(root, name)
        need(not path.exists() and not Path(f"{path}.meta").exists(), "Use a fresh clone")
    for name, content in data.items():
        path = checked(root, name)
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as file:
            file.write(content)
    print("Installed the saved script, two PCM clips and isolated Timeline readback tests")


def verify_sources(root):
    for name, content in fixtures().items():
        need(checked(root, name).read_bytes() == content, f"Changed fixture input {name}")


def session(root, pid):
    def send(name, args):
        # An import can briefly keep the Editor busy. Wait before submitting a
        # new operation. Once submitted, no operation here is retried.
        deadline = time.monotonic() + 45
        while True:
            heartbeat = json.loads(checked(root, "Library/AgentBridge/heartbeat.json").read_text())
            need(pid and heartbeat["pid"] == pid and not heartbeat["isPlaying"], "Wrong Editor or mode")
            if not any(heartbeat.get(k) for k in ("isUpdating", "isCompiling", "busyJobId")):
                break
            need(time.monotonic() < deadline, "Editor stayed busy before dispatch")
            time.sleep(.25)
        return call(root, name, args, timeout=180)

    ping = send("ping", {})
    need(ping["pid"] == pid and ping.get("epoch") and not ping["isPlaying"]
         and ping["unityVersion"] == "6000.5.10f1" and Path(ping["projectPath"]).resolve() == root,
         "Wrong attached Unity version, session or project")
    need({"cutscene_build", "cutscene_preview", "editor_objects", "run_tests"} <= set(ping["commands"]),
         "Missing bridge capability")
    return send, ping["epoch"]


def snapshot(send, epoch, built):
    state = send("editor_objects", {"action": "snapshot", "editorEpoch": epoch})
    names = [r["name"] for r in state["rows"]]
    need(state["activeScene"] == SCENE and state["dirty"] is False and names.count("Player") == 1
         and names.count("Pier Lantern") == 2, "Open the clean North Pier lab scene")
    need(names.count(f"Cutscene_{NAME}") == int(built), "Unexpected director identity")


def check_framing(body, shot):
    # This deliberately targets the marked pier and its neutral capsule. Blue
    # sky/water and orange boards are excluded. A wide shot cannot stand in
    # for the close shot merely by receiving a different PNG or camera label.
    need(shot in ("approach", "beacon"), "Unknown reference shot")
    wide = shot == "approach"
    box = (292, 172, 348, 255) if wide else (248, 118, 392, 250)
    with Image.open(io.BytesIO(body)) as frame:
        need(frame.size == (640, 360), "Unexpected preview dimensions")
        crop = frame.convert("RGBA").crop(box)
    hits = sum(alpha >= 245 and min(r, g, b) > 31 and -27 <= r - b <= 105
               and max(r, g, b) - min(r, g, b) <= 105 for r, g, b, alpha in crop.getdata())
    coverage = hits / (crop.width * crop.height)
    contrast = ImageStat.Stat(crop.convert("L")).stddev[0]
    need(coverage >= (.20 if wide else .32) and contrast >= 4,
         f"{shot} is missing the expected central subject or contrast ({coverage:.1%}, {contrast:.1f})")
    return round(coverage, 4)


def check_preview(root, result, times):
    frames = result["frames"]
    need((result["width"], result["height"]) == (640, 360) and len(frames) == len(times),
         "Incomplete camera frames")
    hashes = []
    for f, t in zip(frames, times):
        need(not f.get("error") and (f["t"], f["shot"]) == (t["t"], t["shot"])
             and f.get("camera"), "Mismatched preview sample")
        path = Path(f["path"])
        need(path.parent == root / "Library/AgentBridge/shots" and path.resolve() == path
             and path.is_file() and path.stat().st_size < 4 * 1024 * 1024, "Invalid shot location")
        body = path.read_bytes()
        need(body[:8] == b"\x89PNG\r\n\x1a\n" and body[12:16] == b"IHDR"
             and struct.unpack(">II", body[16:24]) == (640, 360), "Unexpected frame format")
        hashes.append(sha(body))
        coverage = check_framing(body, f["shot"])
        print(json.dumps(dict(t=f["t"], shot=f["shot"], frame=path.name,
                              sha256=hashes[-1], centralSubjectFraction=coverage)))
    need(hashes[0] != hashes[1], "Expected different wide and close camera frames")


def exercise(root, request, pid, build):
    verify_sources(root)
    send, epoch = session(root, pid)
    stamp = checked(root, STAMP)
    snapshot(send, epoch, not build)
    if build:
        need(not checked(root, DEST).exists(), "Use a fresh destination")
        # Never replay after losing the reply. A subsequent check requires the
        # original intent and a persisted director. It cannot dispatch a build.
        with stamp.open("x") as marker:
            marker.write(PLAN_DIGEST)
        result = send("cutscene_build", {"plan": request["plan"], "save": True})
        need(result["saved"] and result["timeline"] == TIMELINE and result["scene"] == SCENE
             and result["root"] == f"Cutscene_{NAME}" and result["shots"] == 2
             and result["signals"] == 3 and result["audioClips"] == 2, "Unexpected build receipt")
        print(json.dumps({k: result[k] for k in ("saved", "shots", "audioClips", "signals", "cameraMode", "warnings")}))
        snapshot(send, epoch, True)
    need(stamp.read_text() == PLAN_DIGEST, "Different fixture revision")
    before = [sha(checked(root, p).read_bytes()) for p in (TIMELINE, SCENE)]
    result = send("cutscene_preview", {"root": f"Cutscene_{NAME}", "scenePath": SCENE,
                                      "width": 640, "height": 360, "times": request["times"]})
    check_preview(root, result, request["times"])
    snapshot(send, epoch, True)
    tests = send("run_tests", {"mode": "EditMode", "assemblies": ["Pier.Timeline.Tests"]})
    print(json.dumps({k: tests[k] for k in ("mode", "passed", "failed", "skipped", "inconclusive")}))
    for failure in tests.get("failures", []):
        print(json.dumps({"test": failure.get("name"), "message": str(failure.get("message", "")).replace(str(root), "<lab>")[:600]}))
    need(tests["mode"] == "EditMode" and tests["passed"] == 3 and tests["failed"] == 0
         and tests["skipped"] == 0 and tests["inconclusive"] == 0,
         "Inspect Timeline readback failures in the disposable Editor")
    verify_sources(root)
    need(before == [sha(checked(root, p).read_bytes()) for p in (TIMELINE, SCENE)],
         "The saved scene or Timeline changed during readback")
    print(json.dumps(dict(timeline=before[0], scene=before[1], plan=PLAN_DIGEST)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "run", "check"])
    parser.add_argument("root", type=Path)
    parser.add_argument("plan", type=Path)
    parser.add_argument("--pid", type=int)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    request = validate(root, args.plan)
    if args.action == "prepare":
        prepare(root)
    else:
        exercise(root, request, args.pid, args.action == "run")


if __name__ == "__main__":
    main()
