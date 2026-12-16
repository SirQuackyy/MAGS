"""Exercise native MAGS Save As routing without a Unity Editor or scene files.

Use a debug-assertion desktop binary and a new directory. The synthetic peer
accepts only ping, state reads and three conditional Save As requests.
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

SOURCE = "Assets/Original.unity"
COPY = "Assets/Alternate.unity"
EPOCH = "save-as-fixture"


def scene(copied):
    path = COPY if copied else SOURCE
    selected = dict(id="copy-1" if copied else "source-1", name="Signal", scene=path,
                    parent="", dirty=not copied, position=[0, 0, 0], rotation=[0, 0, 0],
                    scale=[1, 1, 1])
    return dict(epoch=EPOCH, activeScene=path, dirty=not copied, playing=False, paused=False,
                treeRevision=2 if copied else 1, revision=8 if copied else 7, selection=selected)


class Peer:
    def __init__(self, root):
        self.identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion="Save As fixture")
        self.state = scene(False)
        self.saves = []
        self.snapshots = []
        self.seen = set()
        self.pings = 0

    def respond(self, request):
        ident = request["id"]
        need(request["protocol"] == 1 and ident not in self.seen, "Wrong protocol or repeated ID")
        self.seen.add(ident)
        response = dict(protocol=1, id=ident, ok=True)
        if request["command"] == "ping":
            self.pings += 1
            response["result"] = dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
            return response, 0
        args = request["args"]
        need(request["command"] == "editor_objects" and args["editorEpoch"] == EPOCH,
             "Unexpected command or Editor epoch")
        action = args["action"]
        if action in ("snapshot", "status"):
            response["result"] = dict(self.state)
            if action == "snapshot":
                self.snapshots.append(self.state["revision"])
                row = dict(self.state["selection"], depth=0)
                response["result"].update(rows=[row], limited=False)
            return response, 0
        need(action == "saveAs" and len(self.saves) < 3, "Unexpected action or replay")
        need(request["timeoutMs"] == 120000, "Missing chooser timeout")
        need(args == dict(action="saveAs", revision=self.state["revision"],
                          id=self.state["selection"]["id"], expectedEpoch=EPOCH, editorEpoch=EPOCH),
             "Wrong origin, selection, revision or injected destination")
        self.saves.append(dict(id=ident, revision=args["revision"]))
        if len(self.saves) == 1:
            response.update(ok=False, error="Save cancelled")
        elif len(self.saves) == 2:
            self.state = scene(True)
            response["result"] = dict(self.state)
            return response, 6.75  # exceed the old six-second IPC timeout
        else:
            response["result"] = dict(self.state, epoch="stale", revision=9,
                                      activeScene="Assets/Wrong Project.unity")
        return response, 0


def verify(peer, trace):
    rows = [json.loads(line.removeprefix("MAGS_SAVE_AS ")) for line in trace.splitlines()
            if line.startswith("MAGS_SAVE_AS ")]
    steps = ("focus ctrl-1 ctrl-shift-s cmd-shift-s busy ctrl-shift-s held prompt "
             "ctrl-shift-s cmd-shift-s finish").split()
    need([r["step"] for r in rows] == steps and all(i == r["i"] for i, r in enumerate(rows)),
         "Incomplete Save As replay")
    need(not any(s in trace for s in ["MAGS_INPUT_GUARD", "MAGS_INPUT_TIMEOUT", "panicked at"]),
         "Replay guard, timeout or panic")
    need(all(r["root"] for r in rows[1:8]) and all(r["field"] for r in rows[8:]),
         "Editor and composer did not own the expected keystrokes")
    need(all(r["panel"] == "Scene" for r in rows[2:]), "Wrong destination")
    need([r["i"] for r in rows if r["busy"]] == [4] and rows[3]["cancelled"] and rows[6]["stale"],
         "Cancellation, duplicate-in-flight input or stale epoch handling failed")
    for i, row in enumerate(rows):
        expected = scene(i >= 5)
        need((row["scene"], row["id"], row["revision"], row["dirty"]) ==
             (expected["activeScene"], expected["selection"]["id"], expected["revision"], expected["dirty"]),
             f"Unexpected scene or selection at observation {i}")
    need(peer.pings == 1 and peer.snapshots == [7, 8], "Unexpected reconnect or refresh")
    need([s["revision"] for s in peer.saves] == [7, 7, 8], "Duplicate or missing Save As")
    receipts = re.findall(r'^MAGS_RECEIPT "saveAs" ok=(\w+) ms=(\d+)', trace, re.M)
    need([ok for ok, _ in receipts] == ["false", "true", "false"] and int(receipts[1][1]) > 6000,
         "Missing cancellation, slow success or rejected stale reply")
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
    peer = Peer(root)
    prefs = str(root / "Library/Preferences")
    env = dict(HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs, PATH="/usr/bin:/bin",
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="save-as", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    def heartbeat():
        publish(bridge / "heartbeat.json", dict(**peer.identity, protocol=1, utcMs=time.time_ns() // 1000000))

    heartbeat()
    log = out / "input.log"
    with log.open("x") as output, subprocess.Popen([binary], env=env, cwd=out, stdout=output,
                                                     stderr=subprocess.STDOUT) as proc:
        delayed = None
        resume_at = 0.
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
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
                    resume_at = now + .5
                    delayed = None
                for path in (bridge / "inbox").glob("*.json"):
                    request = json.loads(path.read_text())
                    need(request["id"] == path.stem and delayed is None, "Overlapping or wrong request")
                    path.unlink()
                    reply, delay = peer.respond(request)
                    receipt = bridge / "outbox" / path.name
                    if delay:
                        delayed = (now + delay, receipt, reply)
                    else:
                        publish(receipt, reply)
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and delayed is None, "MAGS failed or quit before the delayed reply")
    rows = verify(peer, log.read_text())
    need(not (root / ".git").exists() and not any((root / "Assets").iterdir()), "Fixture was modified")
    (out / "observations.json").write_text(json.dumps(dict(steps=rows, saves=peer.saves), indent=2))
    print("PASS native Save As routing against synthetic Unity, slow receipt, cancellation, stale reply and focus")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
