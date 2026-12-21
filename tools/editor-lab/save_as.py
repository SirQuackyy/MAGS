"""Exercise native MAGS Save As routing without a Unity Editor or scene files.

Use a debug-assertion desktop binary and a new directory. The synthetic peer
accepts only ping, state reads and the expected conditional saves. The default
keeps the original Save As replay. Additional cases exercise a blocked Editor
heartbeat, ordinary Save of an untitled scene and a changed session. On macOS,
--case camera adds a private wire-v3 peer with a mid-frame dialog stall.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

from chooser_camera import Camera
from hierarchy_groups import publish
from review_inputs import need

SOURCE = "Assets/Original.unity"
COPY = "Assets/Alternate.unity"
EPOCH = "save-as-fixture"
CASES = ("default", "delayed", "untitled", "identity", "camera")
CHOOSER_SECONDS = 6.75
POST_RECEIPT_SECONDS = 5.25


def scene(copied, untitled=False):
    path = COPY if copied else ("" if untitled else SOURCE)
    selected = dict(id="copy-1" if copied else "source-1", name="Signal", scene=path,
                    parent="", dirty=not copied, position=[0, 0, 0], rotation=[0, 0, 0],
                    scale=[1, 1, 1])
    return dict(epoch=EPOCH, activeScene=path, dirty=not copied, playing=False, paused=False,
                treeRevision=2 if copied else 1, revision=8 if copied else 7, selection=selected)


class Peer:
    def __init__(self, root, case="default"):
        need(case in CASES, "Unknown Save As scenario")
        self.case = case
        self.camera = Camera() if case == "camera" else None
        self.identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion="Save As fixture")
        self.state = scene(False, case == "untitled")
        self.saves = []
        self.snapshots = []
        self.seen = set()
        self.pings = 0
        self.pending = None
        self.recoveries = []
        self.changed = False

    def receipt_published(self, ident, now):
        if self.pending is None:
            return now + .5  # Original successful Save As scenario.
        need(ident == self.pending["id"] and "published" not in self.pending, "Wrong delayed receipt")
        self.pending["published"] = now
        return now + POST_RECEIPT_SECONDS

    def heartbeat_published(self, now):
        if self.pending is None or "heartbeatAfterMs" in self.pending:
            return
        need("published" in self.pending, "Heartbeat resumed during the chooser")
        elapsed = now - self.pending["published"]
        need(elapsed >= POST_RECEIPT_SECONDS, "Heartbeat resumed before the post-receipt pause")
        self.pending["heartbeatAfterMs"] = round(1000 * elapsed)

    def respond(self, request, *, trace=None):
        need(not self.changed, "Request after the Editor identity changed")
        need(not self.camera or not self.camera.released, "Request after camera release")
        ident = request["id"]
        need(request["protocol"] == 1 and ident not in self.seen, "Wrong protocol or repeated ID")
        self.seen.add(ident)
        response = dict(protocol=1, id=ident, ok=True)
        if request["command"] == "ping":
            need(self.pings == 0, "Unexpected reconnect")
            self.pings += 1
            commands = ["ping", "editor_objects"]
            if self.camera:
                commands.extend(["viewport_open", "viewport_close"])
            response["result"] = dict(**self.identity, epoch=EPOCH, commands=commands)
            return response, 0
        args = request["args"]
        if self.camera and request["command"] == "viewport_open":
            need(self.snapshots == [7] and self.pending is None, "Out-of-order camera open")
            response["result"] = self.camera.open(args, EPOCH)
            return response, 0
        if self.camera and request["command"] == "viewport_close":
            # The worker releases its authenticated owner when GPUI quits.
            # A close during the dialog or before the last paint must fail.
            rows = observations(trace or "")
            need(rows and rows[-1]["step"] == "finish" and request.get("timeoutMs") == 6000,
                 "Camera closed before the final observation or with the wrong deadline")
            verify(self, trace)
            response["result"] = self.camera.release(args, EPOCH)
            return response, 0
        need(request["command"] == "editor_objects", "Unexpected Save As mailbox command")
        need(args.get("editorEpoch") == EPOCH, "Save As Editor epoch changed")
        action = args["action"]
        if self.camera and self.pending is None and action == "status":
            need(request["timeoutMs"] == 6000 and args == dict(action="status", editorEpoch=EPOCH),
                 "Expected ordinary status request")
            self.camera.status(False)
        if self.pending is not None:
            need("heartbeatAfterMs" in self.pending, "Request before a fresh post-dialog heartbeat")
            need(args == dict(action="status", editorEpoch=EPOCH) and 0 < request.get("timeoutMs", 0) <= 2000,
                 "Expected only a bounded read-only epoch check after the dialog")
            if self.camera:
                self.camera.status(True)
            self.changed = self.case == "identity"
            self.recoveries.append(dict(id=self.pending["id"], statusId=ident,
                                        heartbeatAfterMs=self.pending["heartbeatAfterMs"],
                                        changed=self.changed))
            self.pending = None
        if action in ("snapshot", "status"):
            response["result"] = dict(self.state)
            if self.changed:
                response["result"]["epoch"] = "replacement-editor"
            if action == "snapshot":
                self.snapshots.append(self.state["revision"])
                row = dict(self.state["selection"], depth=0)
                response["result"].update(rows=[row], limited=False)
            return response, 0
        expected = "save" if self.case == "untitled" and len(self.saves) < 2 else "saveAs"
        need(action == expected and len(self.saves) < (1 if self.case in ("identity", "camera") else 3),
             "Unexpected action or replay")
        need(request["timeoutMs"] == 120000, "Missing chooser timeout")
        need(args == dict(action=expected, revision=self.state["revision"],
                          id=self.state["selection"]["id"], expectedEpoch=EPOCH, editorEpoch=EPOCH),
             "Wrong origin, selection, revision or injected destination")
        self.saves.append(dict(id=ident, revision=args["revision"], action=action))
        if len(self.saves) == 1:
            if self.camera:
                self.camera.pause()
            response.update(ok=False, error="Save cancelled")
        elif len(self.saves) == 2:
            self.state = scene(True)
            response["result"] = dict(self.state)
        else:
            response["result"] = dict(self.state, epoch="stale", revision=9,
                                      activeScene="Assets/Wrong Project.unity")
            return response, 0
        if self.case != "default":
            self.pending = dict(id=ident)
        return response, CHOOSER_SECONDS if self.pending or len(self.saves) == 2 else 0


def observations(trace):
    return [json.loads(line.removeprefix("MAGS_SAVE_AS ")) for line in trace.splitlines()
            if line.startswith("MAGS_SAVE_AS ")]


def check_write_origin(peer, trace):
    # Correlate the request with a real input before answering. Cancellation
    # leaves the same revision, so comparing arguments alone misses a replay.
    rows = observations(trace)
    count = len(peer.saves)
    allowed = [(2,), (3, 4), (5,)]
    need(count < len(allowed) and len(rows) > allowed[count][0] and rows[-1]["i"] in allowed[count],
         "Save without a new user input")
    expected_key = ["ctrl-shift-s", "cmd-shift-s", "ctrl-shift-s"][count]
    if peer.case == "untitled" and count < 2:
        expected_key = expected_key.replace("-shift", "")
    trigger = rows[allowed[count][0]]
    need(trigger["i"] == allowed[count][0] and trigger["step"] == expected_key
         and trigger["root"] and not trigger["field"] and not trigger["busy"],
         "Write did not originate from the focused editor")


def disconnections(trace):
    return [json.loads(line.removeprefix("MAGS_SAVE_LOST ")) for line in trace.splitlines()
            if line.startswith("MAGS_SAVE_LOST ")]


def save_receipts(trace):
    return re.findall(r'^MAGS_RECEIPT "(saveAs|save)" ok=(\w+) ms=(\d+)', trace, re.M)


def verify(peer, trace):
    rows = observations(trace)
    identity = peer.case == "identity"
    untitled = peer.case == "untitled"
    steps = ("focus ctrl-1 ctrl-shift-s cmd-shift-s busy ctrl-shift-s held prompt "
             "ctrl-shift-s cmd-shift-s finish").split()
    if untitled:
        steps[2:4] = ["ctrl-s", "cmd-s"]
    if identity:
        steps = steps[:3]
    if peer.camera:
        steps = steps[:3] + ["busy", "resumed", "finish"]
    need([r["step"] for r in rows] == steps and all(i == r["i"] for i, r in enumerate(rows)),
         "Incomplete Save As replay")
    need(not any(s in trace for s in ["MAGS_INPUT_GUARD", "MAGS_INPUT_TIMEOUT", "panicked at"]),
         "Replay guard, timeout or panic")
    need(all(r["root"] and not r["field"] for r in rows[1:8])
         and all(r["field"] and not r["root"] for r in rows[8:]),
         "Editor and composer did not own the expected keystrokes")
    need(all(r["panel"] == "Scene" for r in rows[2:]), "Wrong destination")
    lost = disconnections(trace)
    if identity:
        need(peer.changed and lost == [dict(connected=False, busy=False, cancelled=True,
                                            changed=True, revision=7, dirty=True)],
             "Missing confirmed cancellation and safe disconnect after identity change")
        need(not any(r["busy"] for r in rows), "Unexpected write before cancellation")
    elif peer.camera:
        need(not lost and not peer.changed and [r["i"] for r in rows if r["busy"]] == [3]
             and all(r["cancelled"] and not r["stale"] for r in rows[4:]),
             "Missing save cancellation or unexpected disconnection")
    else:
        need(not lost and not peer.changed, "Unexpected Editor identity loss")
        need([r["i"] for r in rows if r["busy"]] == [4] and rows[3]["cancelled"] and rows[6]["stale"],
             "Cancellation, duplicate-in-flight input or stale epoch handling failed")
    for i, row in enumerate(rows):
        expected = scene(i >= 5 and not peer.camera, untitled)
        need((row["scene"], row["id"], row["revision"], row["dirty"]) ==
             (expected["activeScene"], expected["selection"]["id"], expected["revision"], expected["dirty"]),
             f"Unexpected scene or selection at observation {i}")
    single = identity or bool(peer.camera)
    need(peer.pings == 1 and peer.snapshots == ([7] if single else [7, 8]), "Unexpected reconnect or refresh")
    actions = ["save" if untitled else "saveAs"] * 2 + ["saveAs"]
    expected_writes = list(zip(actions, [7, 7, 8]))[:1 if single else 3]
    need([(s["action"], s["revision"]) for s in peer.saves] == expected_writes, "Duplicate or missing save")
    receipts = save_receipts(trace)
    expected_receipts = list(zip(actions, ["false", "true", "false"]))[:len(expected_writes)]
    need([(action, ok) for action, ok, _ in receipts] == expected_receipts, "Wrong save receipts")
    if peer.case == "default":
        need(int(receipts[1][2]) > 6000, "Missing slow success")
    else:
        count = 1 if single else 2
        need(peer.pending is None and [r["id"] for r in peer.recoveries] ==
             [s["id"] for s in peer.saves[:count]], "Missing status after heartbeat recovery")
        for recovery, (_, _, ms) in zip(peer.recoveries, receipts[:count], strict=True):
            need(recovery["heartbeatAfterMs"] >= POST_RECEIPT_SECONDS * 1000
                 and recovery["changed"] == identity, "Wrong post-dialog identity or timing")
            need(int(ms) > 6000, "The chooser did not exercise the extended timeout")
    if peer.camera:
        peer.camera_evidence = peer.camera.verify(rows, trace)
    return rows


def run(args):
    need(sys.platform == "darwin", "This sequence exercises both macOS aliases")
    binary = args.binary.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir()
    root = out / "Save As Fixture"
    bridge = root / "Library/AgentBridge"
    for path in (bridge / "inbox", bridge / "outbox", root / "Assets"):
        path.mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-save-as-fixture"):
        (root / marker).touch()
    peer = Peer(root, args.case)
    prefs = str(root / "Library/Preferences")
    env = dict(HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs, PATH="/usr/bin:/bin",
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="save-as", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    if args.case != "default":
        env["MAGS_SAVE_AS_CASE"] = args.case
    if peer.camera:
        (root / ".mags-chooser-camera").touch()
        del env["MAGS_DISABLE_STREAM"]
        env.update(MAGS_TRACE_STREAM="1", MAGS_PREVIEW_SIZE="960x540")

    def heartbeat():
        publish(bridge / "heartbeat.json", dict(**peer.identity, protocol=1, utcMs=time.time_ns() // 1000000))
        peer.heartbeat_published(time.monotonic())

    heartbeat()
    log = out / "input.log"
    with log.open("x") as output, subprocess.Popen([binary], env=env, cwd=out, stdout=output,
                                                     stderr=subprocess.STDOUT) as proc:
        if peer.camera:
            peer.camera.pid = proc.pid
        delayed = None
        resume_at = 0.
        try:
            start = last = time.monotonic()
            while proc.poll() is None or (peer.camera and any((bridge / "inbox").glob("*.json"))):
                now = time.monotonic()
                need(now - start < 55, "Desktop replay timed out")
                # The interactive Editor cannot tick while its native
                # save panel owns the main thread. The reply can arrive
                # before the next heartbeat, even for a successful save.
                if not delayed and now >= resume_at and now - last > .25:
                    heartbeat()
                    last = now
                if delayed and now >= delayed[0]:
                    publish(*delayed[1:])
                    resume_at = peer.receipt_published(delayed[2]["id"], time.monotonic())
                    delayed = None
                for path in (bridge / "inbox").glob("*.json"):
                    request = json.loads(path.read_text())
                    need(request["id"] == path.stem and delayed is None, "Overlapping or wrong request")
                    closing = peer.camera and request["command"] == "viewport_close"
                    need(proc.poll() is None or closing, "Unexpected request after desktop exit")
                    if peer.case != "default" and request.get("args", {}).get("action") in ("save", "saveAs"):
                        check_write_origin(peer, log.read_text())
                    reply, delay = peer.respond(request, trace=log.read_text() if closing else None)
                    path.unlink()
                    receipt = bridge / "outbox" / path.name
                    if delay:
                        delayed = (time.monotonic() + delay, receipt, reply)
                    else:
                        publish(receipt, reply)
                if peer.camera:
                    try:
                        peer.camera.tick()
                    except ConnectionError:
                        # EOF can precede the final owner-release request. Keep
                        # servicing that mailbox only after a complete replay.
                        trace = log.read_text()
                        rows = observations(trace)
                        if not rows or rows[-1]["step"] != "finish":
                            raise
                        verify(peer, trace)
                        peer.camera.close()
                time.sleep(.01)
        finally:
            if peer.camera:
                peer.camera.close()
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and delayed is None, "MAGS failed or quit before the delayed reply")
    need(not any((bridge / "inbox").glob("*.json")), "Unconsumed request after replay")
    trace = log.read_text()
    rows = verify(peer, trace)
    need(not (root / ".git").exists() and not any((root / "Assets").iterdir()), "Fixture was modified")
    receipts = [dict(action=action, ok=ok == "true", ms=int(ms)) for action, ok, ms in save_receipts(trace)]
    evidence = dict(case=peer.case, steps=rows, saves=peer.saves, recoveries=peer.recoveries,
                    snapshots=peer.snapshots, pings=peer.pings, receipts=receipts,
                    disconnections=disconnections(trace))
    if peer.camera:
        evidence["camera"] = peer.camera_evidence
    (out / "observations.json").write_text(json.dumps(evidence, indent=2))
    print(f"PASS native GPUI and synthetic Unity peer, {peer.case}, "
          f"{len(peer.saves)} conditional requests, {len(peer.recoveries)} post-dialog checks")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--case", choices=CASES, default="default",
                        help="Delayed heartbeat, untitled Save, changed epoch or a paused binary camera")
    run(parser.parse_args())
