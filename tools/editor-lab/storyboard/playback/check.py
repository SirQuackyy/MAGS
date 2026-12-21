"""Install then run one isolated Editor-hosted Timeline PlayMode comparison."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys
import time
import uuid

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from probe import call


PLAN_DIGEST = "8fb41ac13cd3deb62ba0f5674e7efe05e10761c28bf56c04a5386b3da6c423e4"
STAMP = ".mags-timeline-issued"
SCENE = "Assets/North Pier.unity"
TIMELINE = "Assets/_Project/Cutscenes/MagsPierCues/MagsPierCues.playable"
ASSEMBLY = "Pier.Timeline.Playback.Tests"
TICK_TOLERANCE, FRAME_TOLERANCE, MAX_STEP = 1e-7, .0001, .100
MAX_TRANSITION_FRAMES = 3
BLEND_DURATION = .25
CASES = ("Triggered", "Control", "Blended")
VOICES = "Voices"
TESTS = (ASSEMBLY + ".asmdef", "TimelinePlaybackTests.cs", "TimelineVoicePlayback.cs")
DEST = "Assets/MagsTimelinePlaybackTests"
EVIDENCE = "Library/MagsTimelinePlayback"
BRIDGE = "Packages/com.studio.agentbridge/Editor/Commands/CutsceneCommands.cs"
# The validated 7142ad9 controller-binding command predates camera interpolation.
# This fixture always uses the original version-one camera plan and command.
BASELINE = "aab41df4e4b69650445ae8d380871d76819e9a9db92e7ca7c287574effd8f794"


def need(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def checked(root, rel):
    path = root / rel
    need(path.resolve() == path and path.is_relative_to(root), "Linked or nonlocal path")
    return path


def sha(data):
    return hashlib.sha256(data).hexdigest()


def session(root, pid, *, returning=False):
    mailbox = checked(root, "Library/AgentBridge")
    for name in ("inbox", "outbox", "jobs"):
        checked(mailbox, name)

    def send(command, arguments):
        deadline = time.monotonic() + 45
        while True:
            h = json.loads(checked(mailbox, "heartbeat.json").read_text())
            need(h["pid"] == pid and (returning or h["isPlaying"] is False)
                 and Path(h["projectPath"]).resolve() == root,
                 "Wrong Editor, project or mode")
            if h["isPlaying"] is False and not any(h.get(k) for k in ("isUpdating", "isCompiling", "busyJobId")):
                break
            need(time.monotonic() < deadline, "Editor remained busy")
            time.sleep(.25)
        return call(root, command, arguments, timeout=180)

    ping = send("ping", {})
    need(ping["pid"] == pid and ping.get("epoch") and not ping["isPlaying"]
         and ping["unityVersion"] == "6000.5.10f1" and Path(ping["projectPath"]).resolve() == root
         and {"cutscene_build", "editor_objects", "run_tests"} <= set(ping["commands"]),
         "Incorrect Unity version, session or bridge capabilities")
    # Unity's PlayMode receipt and scratch cleanup can arrive before the
    # runner finishes restoring the original EditMode hierarchy.
    deadline = time.monotonic() + 12
    while True:
        state = send("editor_objects", {"action": "snapshot", "editorEpoch": ping["epoch"]})
        names = [row["name"] for row in state["rows"]]
        if (state["activeScene"] == SCENE and state["dirty"] is False and names.count("Player") == 1
                and names.count("Pier Lantern") == 2 and names.count("Cutscene_MagsPierCues") == 1):
            break
        need(returning and time.monotonic() < deadline,
             f"Open the clean North Pier fixture with its existing Timeline "
             f"(expected scene: {state['activeScene'] == SCENE}, dirty: {state['dirty']}, rows: {len(names)})")
        time.sleep(.5)
    return send


def inputs(root):
    need(root.name == "Lab" and checked(root, ".mags-disposable").is_file()
         and checked(root, STAMP).read_text() == PLAN_DIGEST
         and checked(root, "Assets/Editor/PierLab.cs").is_file() and not (root / ".git").exists(),
         "Use a marked, built North Pier Timeline clone")
    watched = (SCENE, SCENE + ".meta", TIMELINE, TIMELINE + ".meta", BRIDGE,
               "Design/cutscenes/MagsPierCues.toml", "Assets/MagsPierCues/Bell.wav",
               "Assets/MagsPierCues/Reply.wav")
    digests = {key: sha(checked(root, key).read_bytes()) for key in watched}
    bundled = HERE.parents[3] / "crates/studio-templates/bundle" / BRIDGE
    need(digests[BRIDGE] in (BASELINE, sha(bundled.read_bytes())), "Unexpected controller binding bridge")
    return digests


def prepare(root):
    before = inputs(root)
    need(not checked(root, "Temp/UnityLockfile").exists(), "Close the lab before installing playback tests")
    folder, evidence = checked(root, DEST), checked(root, EVIDENCE)
    need(not folder.exists() and not checked(root, DEST + ".meta").exists() and not evidence.exists(),
         "Use a fresh clone with no previous playback installation")
    ticket = uuid.uuid4().hex
    # A clean clone can omit the entire Unity cache. Create only our local
    # evidence directory before installing the test assembly.
    evidence.mkdir(parents=True)
    folder.mkdir()
    for file in TESTS:
        with (folder / file).open("xb") as stream:
            stream.write((HERE / file).read_bytes())
    with (evidence / "prepared.json").open("x") as stream:
        json.dump(dict(ticket=ticket, inputs=before), stream)
    print("Installed four isolated Timeline playback tests. Open the saved North Pier lab scene.")


def verify_case(row, ticket, take):
    triggered = take != "Control"
    need(take in CASES and row["ticket"] == ticket and row["take"] == take,
         "Wrong case or playback session")
    for key in ("links", "deliveries", "frames", "previousFrame", "crossingFrame",
                "deliveredFrame", "transitionFrame"):
        need(type(row.get(key)) is int, f"Invalid {key} in {take}")
    for key in ("marker", "previousTime", "crossingTime", "deliveredDelta", "deliveredTime",
                "maximumTime", "lampHeight", "otherHeight"):
        need(type(row.get(key)) in (int, float) and math.isfinite(row[key]), f"Invalid {key} in {take}")
    need(row["links"] == int(triggered) and row["deliveries"] == 1 and row["frames"] >= 2
         and row["deliveredFrame"] > 0 and abs(row["marker"] - .5) <= TICK_TOLERANCE
         and .5 < row["maximumTime"] <= 1.251
         and row["maximumTime"] >= row["deliveredTime"] - TICK_TOLERANCE,
         f"Missing or late signal in {take}")
    need(row["previousFrame"] > 0 and 0 <= row["crossingFrame"] - row["previousFrame"] <= 1
         and row["deliveredFrame"] == row["crossingFrame"]
         and 0 <= row["previousTime"] < row["marker"] - TICK_TOLERANCE <= row["crossingTime"]
         and abs(row["deliveredTime"] - row["crossingTime"]) <= TICK_TOLERANCE,
         f"Signal missed the first marker crossing in {take}")
    need(0 < row["deliveredDelta"] <= MAX_STEP
         and row["crossingTime"] - row["previousTime"] <= row["deliveredDelta"] + FRAME_TOLERANCE,
         f"Marker crossing exceeded one bounded game frame in {take}")
    need(row["dimmed"] is triggered and row["otherIdle"] is True
         and abs(row["lampHeight"] - (1.5 if triggered else .25)) < .0001
         and abs(row["otherHeight"] - .25) < .0001, f"Wrong lamp moved in {take}")
    transition = row["transitionFrame"]
    if take == "Blended":
        for key in ("blendStartFrame", "intermediateFrames"):
            need(type(row.get(key)) is int, f"Invalid {key} in {take}")
        for key in ("blendStartTime", "settledTime", "firstIntermediateHeight", "lastIntermediateHeight"):
            need(type(row.get(key)) in (int, float) and math.isfinite(row[key]), f"Invalid {key} in {take}")
        need(0 <= row["blendStartFrame"] - row["deliveredFrame"] <= MAX_TRANSITION_FRAMES
             and transition > row["blendStartFrame"] and row["intermediateFrames"] >= 2
             and row["deliveredTime"] - TICK_TOLERANCE <= row["blendStartTime"]
             and row["settledTime"] <= row["maximumTime"]
             and BLEND_DURATION - MAX_STEP <= row["settledTime"] - row["blendStartTime"] <= BLEND_DURATION + MAX_STEP
             and .251 < row["firstIntermediateHeight"] < row["lastIntermediateHeight"] < 1.499
             and row["lastIntermediateHeight"] - row["firstIntermediateHeight"] > .1,
             "Missing or invalid time-bounded intermediate blend poses")
        return
    need(0 <= transition - row["deliveredFrame"] <= MAX_TRANSITION_FRAMES if triggered else transition == -1,
         f"Premature, late or unexpected state transition in {take}")


def verify_voices(row, ticket):
    need(row["ticket"] == ticket and row["take"] == VOICES, "Wrong voice playback session")
    need(type(row["rate"]) is int and 22050 <= row["rate"] <= 192000,
         "Wrong output sample rate")
    for name in ("silentBefore", "bellAlone", "bothVoices", "silentAfter"):
        need(type(row[name]) is int and row[name] >= 2, f"Missing voice observation {name}")
    expected = dict(bellStart=2.517, bellEnd=3.517, replyStart=2.917, replyEnd=3.667)
    for name, time in expected.items():
        need(type(row[name]) in (int, float) and abs(row[name] - time) <= TICK_TOLERANCE,
             f"Wrong audio track time {name}")
    for name in ("bellPeak", "replyPeak"):
        need(type(row[name]) in (int, float) and .008 < row[name] <= 1.,
             f"Missing fixture tone {name}")
    need(type(row["quietPeak"]) in (int, float) and 0 <= row["quietPeak"] < .0015,
         "Unexpected signal outside the dialogue cues")


def run(root, pid, *, reconcile=False):
    evidence = checked(root, EVIDENCE)
    prepared = json.loads(checked(evidence, "prepared.json").read_text())
    ticket = prepared["ticket"]
    need(type(pid) is int and pid > 0 and uuid.UUID(hex=ticket).hex == ticket,
         "Expected the exact Editor PID and a valid ticket")
    folder = checked(root, "Assets/MagsPlayback_" + ticket)

    def verify_clean():
        need(inputs(root) == prepared["inputs"], "Original scene, Timeline or bridge changed")
        need(all(checked(root, f"{DEST}/{name}").read_bytes() == (HERE / name).read_bytes()
                 for name in TESTS), "Changed playback test assembly")
        need(not folder.exists() and not checked(root, str(folder.relative_to(root)) + ".meta").exists(),
             "Scratch assets remain in the clone")

    verify_clean()
    if reconcile:
        # A receipt is required. Never infer success from a cleanup file or
        # resubmit when the original acknowledgement is uncertain.
        need(not checked(evidence, "result.json").exists(), "Playback already reconciled")
        receipt = checked(evidence, "tests.json")
        need(receipt.is_file() and checked(evidence, "issued").read_text() == ticket,
             "Missing acknowledged test result for this ticket")
        result = json.loads(receipt.read_text())
    else:
        need({p.name for p in evidence.iterdir()} == {"prepared.json"},
             "Playback already issued or evidence present. Reconcile the prior run without resubmitting.")
        send = session(root, pid)
        with (evidence / "issued").open("x") as intent:
            intent.write(ticket)
        result = send("run_tests", {"mode": "PlayMode", "assemblies": [ASSEMBLY]})
        with (evidence / "tests.json").open("x") as stream:
            json.dump(result, stream, indent=2)
    need(result["mode"] == "PlayMode" and result["passed"] == len(CASES) + 1
         and result["failed"] == result["skipped"] == result["inconclusive"] == 0,
         "Inspect the four PlayMode cases in Library/MagsTimelinePlayback/tests.json")
    # Test completion can precede post-build cleanup and the runner's scene restore.
    deadline = time.monotonic() + 40
    while not checked(evidence, "cleaned").is_file():
        need(time.monotonic() < deadline, "Missing playback cleanup receipt")
        time.sleep(.25)
    for name in ("issued", "started", "ready", "cleaned"):
        need(checked(evidence, name).read_text() == ticket, f"Wrong {name} receipt")
    cases = []
    for take in CASES:
        row = json.loads(checked(evidence, take + ".json").read_text())
        verify_case(row, ticket, take)
        cases.append(row)
    voices = json.loads(checked(evidence, VOICES + ".json").read_text())
    verify_voices(voices, ticket)
    session(root, pid, returning=True)
    verify_clean()
    report = dict(scope="attached Editor PlayMode", passed=len(CASES) + 1, assembly=ASSEMBLY, cases=cases, voices=voices,
                  originalSceneAndTimelineUnchanged=True, scratchAssetsRemoved=True,
                  bridgeSha256=prepared["inputs"][BRIDGE])
    with (evidence / "result.json").open("x") as stream:
        json.dump(report, stream, indent=2)
    print(json.dumps(report))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "run", "reconcile"])
    parser.add_argument("root", type=Path)
    parser.add_argument("--pid", type=int)
    args = parser.parse_args()
    root = args.root.resolve(strict=True)
    if args.action == "prepare":
        prepare(root)
    else:
        run(root, args.pid, reconcile=args.action == "reconcile")
