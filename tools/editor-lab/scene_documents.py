"""K12/K13 native GPUI replay with a private, synthetic protocol-1 Editor.

Use a debug-assertion desktop binary and a new output directory on macOS.
No Unity application, assets or project are present. Run test_scene_documents.py
separately for a display-independent check of the peer and the verifier.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

from hierarchy_groups import publish
from review_inputs import need

EPOCH = "scene-doc-fixture"
SOURCE = "Assets/North Pier.unity"
TARGET = "Assets/Harbour.unity"
INITIAL = ["ctrl-1", "held-new", "ime-open", "focus-field", "field-new", "field-open", "focus-root", "ctrl-o"]
STEPS = INITIAL + ["busy-new", "cmd-n", "busy-open", "ctrl-n", "cmd-o", "restart", "lost"]
LEGACY = INITIAL + ["ctrl-n", "finish"]
PLAN = [("ctrl-o", "openScene", "cancelled"), ("cmd-n", "newScene", "cancelled"),
        ("ctrl-n", "newScene", "created"), ("cmd-o", "openScene", "opened"),
        ("restart", "openScene", "cancelled")]


def state(index, legacy=False):
    path = SOURCE if index < 3 else "" if index == 3 else TARGET
    selected = None if index >= 3 else dict(id="fixture-1", name="Bell", parent="", scene=path,
                                             position=[0, 0, 0], rotation=[0, 0, 0], scale=[1, 1, 1])
    value = dict(epoch=EPOCH, activeScene=path, selection=selected, dirty=index < 3,
                 playing=False, paused=False, revision=7 + max(0, index-2), treeRevision=2 + max(0, index-2))
    if not legacy:
        value.update(sceneDocuments=1, sceneSet="abcdef"[index]*32)
    return value


def rows(trace):
    return [json.loads(s.removeprefix("MAGS_DOCUMENTS ")) for s in trace.splitlines()
            if s.startswith("MAGS_DOCUMENTS ")]


class Peer:
    def __init__(self, root, legacy=False):
        self.identity = dict(pid=os.getpid(), unityVersion="Scene dialogs fixture", projectPath=str(root))
        self.legacy = legacy
        self.seen = set()
        self.pending = "ping"
        self.writes = []
        self.probes = 0
        self.snapshots = 0
        self.ready_at = None

    def publish_receipt(self, now):
        need(self.pending == "chooser", "Unexpected receipt")
        self.pending = "heartbeat"
        self.ready_at = now + .5

    def pulse(self, now):
        if self.pending == "heartbeat":
            need(now >= self.ready_at, "Early heartbeat")
            self.pending = "probe"
        need(self.pending != "chooser", "Heartbeat during modal")

    def request(self, req, trace, now_ms):
        need(req["id"] not in self.seen and req["protocol"] == 1 and req["role"] == "studio",
             "Wrong identity, protocol, role or repeated request")
        self.seen.add(req["id"])
        args = req["args"]
        if self.pending == "ping":
            need(req["command"] == "ping" and args == {}, "Expected initial handshake")
            self.pending = "snapshot"
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"]), 0
        need(self.pending not in ("chooser", "heartbeat", "lost"), "Request during hold or after session loss")
        need(req["command"] == "editor_objects" and args["editorEpoch"] == EPOCH, "Unexpected command or epoch")
        current = state(len(self.writes), self.legacy)
        if self.pending == "probe":
            need(args == dict(action="status", editorEpoch=EPOCH) and 0 < req["timeoutMs"] <= 2000,
                 "Only bounded fresh status may follow a dialog")
            self.probes += 1
            if len(self.writes) == len(PLAN):
                self.pending = "lost"
                current["epoch"] = "changed-after-picker"
            else:
                self.pending = "snapshot"
            return current, 0
        if self.pending == "snapshot":
            need(args == dict(action="snapshot", editorEpoch=EPOCH), "Fresh hierarchy required")
            self.pending = None
            self.snapshots += 1
            name = "Bell" if current["selection"] else "Camera"
            row = dict(id="fixture-1" if name == "Bell" else "camera-1", scene=current["activeScene"],
                       name=name, depth=0, prefab=False)
            return dict(**current, rows=[row], limited=False), 0
        if args["action"] == "status":
            need(args == dict(action="status", editorEpoch=EPOCH, componentOverview=True)
                 and req["timeoutMs"] == 6000, "Malformed ordinary poll")
            return current, 0
        need(not self.legacy and len(self.writes) < len(PLAN), "Unexpected write")
        step, action, outcome = PLAN[len(self.writes)]
        events = rows(trace)
        need(events and events[-1]["step"] == step and events[-1]["active"] and not events[-1]["busy"]
             and not events[-1]["field"], "Write did not originate at the expected focused press")
        issued = args.get("issuedMs")
        need(isinstance(issued, int) and -1000 <= now_ms-issued < 5000 and req["timeoutMs"] == 120000,
             "Expired write or invalid dialog deadline")
        expected = dict(action=action, editorEpoch=EPOCH, expectedEpoch=EPOCH, issuedMs=issued,
                        sceneDocuments=1, sceneSet=current["sceneSet"], activeScene=current["activeScene"],
                        treeRevision=current["treeRevision"], revision=current["revision"],
                        id=(current["selection"] or {}).get("id"))
        need(args == expected, "Stale scene ticket, extra data, wrong action, selection or supplied path")
        self.pending = "chooser"
        self.writes.append(action)
        reply = dict(**state(len(self.writes)), sourceSceneSet=current["sceneSet"], documentAction=action,
                     documentOutcome=outcome)
        return reply, 2.0 if len(self.writes) <= 2 else .35


def check_native_guard(trace):
    failures = [s.removeprefix("MAGS_DOCUMENTS_FAILED ") for s in trace.splitlines()
                if s.startswith("MAGS_DOCUMENTS_FAILED ")]
    guards = [json.loads(s.removeprefix("MAGS_DOCUMENTS_GUARD ")) for s in trace.splitlines()
              if s.startswith("MAGS_DOCUMENTS_GUARD ")]
    if failures == ["inactive display"] and not rows(trace) and not guards:
        raise RuntimeError("BLOCKED: no initial active display; no native pass recorded")
    if len(guards) == 1:
        guard = guards[0]
        if guard["active"] is False and failures == [f"inactive window at {guard['step']}"]:
            raise RuntimeError(f"BLOCKED: window deactivated before {guard['step']}; no native pass recorded")
    # An older driver's combined 'inactive display or wrong focus' cannot
    # establish deactivation. Never classify that as an environment block.
    need(not failures and not guards, "Native guard stopped input: " + ", ".join(failures))


def verify(peer, trace):
    check_native_guard(trace)
    events = rows(trace)
    steps = LEGACY if peer.legacy else STEPS
    need([v["step"] for v in events] == steps, "Missing or out-of-order steps")
    for i, event in enumerate(events):
        step = steps[i]
        index = 0 if peer.legacy or i < 9 else 1 if i < 11 else min(4, i - 9)
        current = state(index, peer.legacy)
        need(event["i"] == i and event["active"] is True and event["field"] == (4 <= i <= 6)
             and event["panel"] == "Scene", f"Focus mismatch at {step}")
        need(event["busy"] == step.startswith("busy-") and event["connected"] == (step != "lost")
             and event["held"] == (step.startswith("busy-") or step == "lost"), f"Submit or preview gate at {step}")
        need((event["revision"], event["tree"], event["dirty"], event["ticket"], event["scene"]) ==
             (current["revision"], current["treeRevision"], current["dirty"], current.get("sceneSet"),
              current["activeScene"]), f"Wrong recovered state at {step}")
        need(event["unconfirmed"] == (step == "lost"), "Unconfirmed receipt was hidden or fabricated")
        if not peer.legacy:
            need(event["cancelled"] == (i in (9, 11)), f"Incorrect cancellation at {step}")
    receipts = re.findall(r'^MAGS_RECEIPT "([^"]+)" ok=(true|false) ms=(\d+)$', trace, re.M)
    if peer.legacy:
        need(events[-1]["unsupported"] and not receipts and peer.pending is None
             and not peer.writes and peer.probes == 0 and peer.snapshots == 1, "Old bridge mutated")
    else:
        need(peer.pending == "lost" and peer.writes == [action for _, action, _ in PLAN]
             and peer.probes == 5 and peer.snapshots == 5, "Replay or missing independent readback")
        need([(a, ok) for a, ok, _ in receipts] == [(a, str(outcome != "cancelled").lower())
             for _, a, outcome in PLAN[:-1]], "Missing, mislabelled or duplicate receipt")
        need(all(int(ms) >= (2400 if i < 2 else 800) for i, (_, _, ms) in enumerate(receipts)),
             "Desktop unlocked before delayed heartbeat")
    return events


def run(out, binary, legacy):
    need(sys.platform == "darwin", "This native replay exercises Ctrl and Cmd aliases on macOS")
    binary = binary.resolve(strict=True)
    out = out.resolve()
    out.mkdir()
    root = out / "Scene Dialog Fixture"
    bridge = root / "Library/AgentBridge"
    for path in (bridge / "inbox", bridge / "outbox", root / "Assets"):
        path.mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-scenes-fixture"):
        (root / marker).touch()
    peer = Peer(root, legacy)
    prefs = str(root / "Library/Preferences")
    env = dict(HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs, PATH="/usr/bin:/bin",
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="scene-documents", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    if legacy:
        env["MAGS_DOCUMENTS_LEGACY"] = "1"

    def heartbeat(now):
        peer.pulse(now)
        publish(bridge / "heartbeat.json", dict(**peer.identity, protocol=1, utcMs=time.time_ns() // 1000000))

    heartbeat(time.monotonic())
    log = out / "input.log"
    delayed = None
    with log.open("x") as output, subprocess.Popen([binary], env=env, cwd=out, stdout=output,
                                                   stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 50, "Desktop replay timeout")
                if delayed and now >= delayed[0]:
                    publish(*delayed[1:])
                    peer.publish_receipt(time.monotonic())
                    delayed = None
                if not delayed and now - last > .25 and now >= (peer.ready_at or 0):
                    heartbeat(now)
                    last = now
                for path in (bridge / "inbox").glob("*.json"):
                    req = json.loads(path.read_text())
                    need(req["id"] == path.stem and delayed is None, "Overlapping or wrong request")
                    result, delay = peer.request(req, log.read_text(), time.time_ns() // 1000000)
                    path.unlink()
                    response = dict(protocol=1, id=req["id"], ok=True, result=result)
                    destination = bridge / "outbox" / path.name
                    if delay:
                        delayed = (time.monotonic() + delay, destination, response)
                    else:
                        publish(destination, response)
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    trace = log.read_text()
    need(proc.returncode == 0 and delayed is None and not any((bridge / "inbox").glob("*.json")),
         "Desktop failed, early exit or unconsumed request")
    need(not (root / ".git").exists() and not any((root / "Assets").iterdir()), "Fixture modified")
    events = verify(peer, trace)
    evidence = dict(legacy=legacy, steps=events, requests=peer.writes, probes=peer.probes, snapshots=peer.snapshots)
    (out / "observations.json").write_text(json.dumps(evidence, indent=2))
    print(f"PASS native GPUI, synthetic Editor, {len(events)} events and {len(peer.writes)} dialog requests")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--legacy", action="store_true", help="Verify old bridge rejection without requests")
    args = parser.parse_args()
    run(args.out, args.binary, args.legacy)
