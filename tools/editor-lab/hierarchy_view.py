"""Click Scene visibility and picking controls in a real, disconnected GPUI window.

    python3 -Bu tools/editor-lab/hierarchy_view.py NEW_OUT --binary DEBUG_STUDIO

Only an empty, synthetic project is used. A fifth request claims success but
leaves both flags unchanged. Require the actual unconfirmed notice and no replay.
"""
import argparse
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import time

from hierarchy_groups import publish
from review_inputs import need

SCENE = "Assets/View Fixture.unity"
SCOPE = "aa23f5624a864cafbf17418c1aa1bc5c"
PREFIX = "GlobalObjectId_V1-2-94f4b94b4a93e66373ce9263d38f27b4-"
SOURCE, TWIN = PREFIX + "111-0", PREFIX + "222-0"
# Before each click and once more after the contradictory response.
STEPS = (
    ("hide", "hidden", False, False, ""),
    ("block", "pickingDisabled", True, False, "Hidden in Unity Scene · Use Show to restore"),
    ("show", "hidden", True, True, "Scene picking disabled · Use Allow picks to restore"),
    ("allow", "pickingDisabled", False, True, "Shown in Unity Scene"),
    ("contradiction", "hidden", False, False, "Scene picking enabled"),
    ("unconfirmed", "", False, False, "Scene flag unconfirmed. Check the eye and picking state in Unity."),
)


def same(a, b):
    return json.dumps(a, sort_keys=True, allow_nan=False) == json.dumps(b, sort_keys=True, allow_nan=False)


def events(trace):
    return [json.loads(s[10:]) for s in trace.splitlines() if s.startswith("MAGS_VIEW ")]


def expected(epoch, i):
    step, field, hidden, blocked, notice = STEPS[i]
    view = dict(version=1, generation=11+i, objectKey=epoch+".17", id=SOURCE, parent="",
                hidden=hidden, pickingDisabled=blocked, reason="")
    return dict(step=step, revision=1+i, view=view, dirty=False, selection=SOURCE, click=field, notice=notice)


class Peer:
    def __init__(self, out):
        self.root = out.resolve(strict=True) / "Hierarchy View Fixture"
        self.root.mkdir()
        self.bridge = self.root / "Library/AgentBridge"
        self.nonce = secrets.token_hex(16)
        self.identity = dict(projectPath=str(self.root), pid=os.getpid(), unityVersion="Hierarchy view fixture")
        self.hello, self.snapshots, self.polls = 0, 0, 0
        self.seen = set()
        self.writes = []
        self.hidden = self.blocked = False
        for folder in (self.root / "Assets", self.bridge / "inbox", self.bridge / "outbox"):
            folder.mkdir(parents=True)
        (self.root / ".mags-disposable").touch(exist_ok=False)
        (self.root / ".mags-hierarchy-view").write_text(self.nonce)

    def isolated(self):
        root = self.root
        for path in (root, root / "Assets", self.bridge / "inbox", self.bridge / "outbox",
                     root / ".mags-disposable", root / ".mags-hierarchy-view"):
            need(path.resolve(strict=True) == path, "Linked test fixture")
        need(not any((root / "Assets").iterdir()) and not os.path.lexists(root / "ProjectSettings")
             and not os.path.lexists(root / ".git") and (root / ".mags-disposable").read_bytes() == b""
             and (root / ".mags-hierarchy-view").read_text() == self.nonce, "Changed fixture boundary")

    def state(self, snapshot=False):
        i = len(self.writes)
        rows = [dict(id=obj, scene=SCENE, name="Pier Lantern", prefab=True, depth=0)
                for obj in (SOURCE, TWIN)]
        selection = dict(**rows[0], parent="", position=[1.4, 1.6, .9], rotation=[0, 0, 0],
                         scale=[.7, 1, .45], dirty=False)
        view = dict(version=1, generation=11+i, objectKey=self.nonce+".17", parent="", id=SOURCE,
                    hidden=self.hidden, pickingDisabled=self.blocked, reason="")
        result = dict(fixtureNonce=self.nonce, epoch=self.nonce, revision=i+1, treeRevision=9,
                      activeScene=SCENE, sceneSet=SCOPE, selection=selection, selectionGroup=None,
                      playing=False, paused=False, dirty=False, hierarchyView=view)
        if snapshot:
            result.update(rows=rows, limited=False)
        return result

    def request(self, req, trace):
        self.isolated()
        need(req["role"] == "studio" and same(req["protocol"], 1) and req["id"] not in self.seen,
             "Duplicate request, unexpected role or protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(args == {} and not self.hello, "Unexpected attach or reconnect")
            self.hello += 1
            return dict(**self.identity, epoch=self.nonce, commands=["ping", "editor_objects"])
        need(self.hello == 1 and req["command"] == "editor_objects" and req["timeoutMs"] == 6000,
             "Unexpected editor operation or deadline")
        if same(args, dict(action="snapshot", editorEpoch=self.nonce)):
            need(not self.snapshots, "Second snapshot")
            self.snapshots += 1
            return self.state(snapshot=True)
        need(self.snapshots == 1, "Read or write before hierarchy")
        if same(args, dict(action="status", editorEpoch=self.nonce, componentOverview=True)):
            self.polls += 1
            return self.state()
        i = len(self.writes)
        need(i < 5 and same(events(trace), [expected(self.nonce, n) for n in range(i+1)]),
             "Unexpected click, replay or presentation")
        before = self.state()["hierarchyView"]
        field = STEPS[i][1]
        issued = args.get("issuedMs")
        need(type(issued) is int and -250 <= time.time_ns() // 10**6 - issued <= 2500,
             "Expired or invalid intent")
        intent = dict(action="hierarchyView", editorEpoch=self.nonce, expectedEpoch=self.nonce,
                      id=SOURCE, sceneSet=SCOPE, scene=SCENE, treeRevision=9, revision=1+i, issuedMs=issued,
                      field=field, value=not before[field], expected=before)
        need(same(args, intent), "Mismatched selection, generation, scope or flag")
        self.writes.append(intent)
        if i < 4:
            if field == "hidden":
                self.hidden = intent["value"]
            else:
                self.blocked = intent["value"]
        return dict(self.state(), hierarchyViewChanged=True)


def verify(peer, trace):
    peer.isolated()
    rows = events(trace)
    need(peer.hello == peer.snapshots == 1 and len(peer.writes) == 5 and not peer.hidden and not peer.blocked,
         "Incorrect write count or final native flag state")
    need(same(rows, [expected(peer.nonce, i) for i in range(len(STEPS))])
         and trace.splitlines().count("MAGS_VIEW_DONE") == 1 and "MAGS_VIEW_FAILED" not in trace,
         "Missing, stale or inconsistent native Hierarchy observations")
    markers = [line for line in trace.splitlines() if line.startswith(("MAGS_VIEW ", "MAGS_RECEIPT ", "MAGS_VIEW_DONE"))]
    need(len(markers) == 12 and markers[-1] == "MAGS_VIEW_DONE" and
         all(markers[i*2].startswith("MAGS_VIEW ") for i in range(6)) and
         all(re.fullmatch(r'MAGS_RECEIPT "hierarchyView" ok=true ms=\d+', markers[i*2+1]) for i in range(5)),
         "Missing, unexpected or reordered command receipt")
    return rows


def run(out, binary, hold_ms):
    binary = binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK) and 0 <= hold_ms <= 3500, "Expected executable and hold of 0–3500 ms")
    out = out.resolve()
    out.mkdir(mode=0o700)
    peer = Peer(out)
    prefs = str(peer.root / "Library/Preferences")
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs, LANG="en_US.UTF-8",
               LOCALAPPDATA=prefs, XDG_DATA_HOME=prefs, MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(peer.root),
               MAGS_CHECK_INPUT="hierarchy-view", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_VIEW_NONCE=peer.nonce, MAGS_VIEW_HOLD_MS=str(hold_ms),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    for key in ("DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "SYSTEMROOT"):
        if key in os.environ:
            env[key] = os.environ[key]

    def pulse():
        peer.isolated()
        publish(peer.bridge / "heartbeat.json", dict(**peer.identity, protocol=1, utcMs=time.time_ns() // 10**6))

    pulse()
    log = out / "input.log"
    with log.open("x") as output, subprocess.Popen([binary], env=env, cwd=out,
                                                   stdout=output, stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now-start < 60, "Native Hierarchy replay timeout")
                if now-last > .25:
                    pulse()
                    last = now
                for path in (peer.bridge / "inbox").glob("*.json"):
                    need(path.resolve(strict=True) == path and path.is_file(), "Unexpected mailbox link")
                    req = json.loads(path.read_text())
                    need(path.stem == req["id"], "Request ID mismatch")
                    result = peer.request(req, log.read_text())
                    path.unlink()
                    publish(peer.bridge / "outbox" / path.name, dict(protocol=1, id=req["id"], ok=True, result=result))
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and not any((peer.bridge / "inbox").glob("*.json")), "Desktop failed or left a request")
    rows = verify(peer, log.read_text())
    with (out / "observations.json").open("x") as evidence:
        json.dump(dict(scope="native GPUI with synthetic peer only", observations=rows, writes=peer.writes,
                       statusPolls=peer.polls, noReplay=True), evidence, indent=2)
    print("PASS native GPUI synthetic Hierarchy · five clicks · four inverses/changes · one contradictory response · no replay")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Hold after blocking picks with both flags active")
    args = parser.parse_args()
    run(args.out, args.binary, args.hold_ms)
