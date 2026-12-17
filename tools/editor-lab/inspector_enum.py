"""Run a native GPUI Inspector replay against a fresh synthetic protocol peer.

The output directory must be new. No Unity project, Editor or service is used.
The single accepted set operation changes only this process's in-memory row.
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

EPOCH = "enum-offline"
SCENE = "Assets/Enum Fixture.unity"
KEY = "enum-fixture.route"
SOURCE = "enum-source"
FIRST = ["Start", "First", "Second", "Last"]
SECOND = ["Start", "First", "Last", "Second"]
STEPS = ("ctrl-3 open picker down up last cancel reopen-picker race-last race "
         "stale-apply reject reopen-component fresh-picker fresh-last apply finish").split()


def events(log):
    return [json.loads(s.removeprefix("MAGS_ENUM ")) for s in log.splitlines() if s.startswith("MAGS_ENUM ")]


def same(a, b):
    # Python considers True equal to 1. A protocol choice is strictly an integer.
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


class ReplayInterrupted(ValueError):
    """Still a failed run. Only issued with a fully matched prefix and peer state."""


def guard_stop(log):
    """Return only a known guard and a bounded step name, never raw fixture data."""
    markers = [s for s in log.splitlines() if s.startswith("MAGS_")]
    failures = [s for s in markers if s.startswith("MAGS_ENUM_FAILED ")]
    if len(failures) != 1 or markers[-1] != failures[0] or "MAGS_ENUM_DONE" in markers:
        return None
    cause = failures[0].removeprefix("MAGS_ENUM_FAILED ")
    match = re.fullmatch(r"Input guard before ([a-z0-9-]{1,48}): "
                         r"(inactive-window|active-window-changed|keyboard-focus|ime|pending-input|modifier|inspector-window|overlay)", cause)
    if match:
        return match.groups()
    # Historical binaries don't distinguish window activity, keyboard focus,
    # pending chords, composition and held modifiers. Never guess which failed.
    match = re.fullmatch(r"(?:Unexpected focus before|Unexpected active window or overlay before|"
                         r"Unexpected active window at|Unexpected attached focus at|Unexpected picker focus at|"
                         r"Focus lost before|Wrong focus at|Lost handoff focus at) ([a-z0-9-]{1,48})", cause)
    return (match[1], "combined input guard, specific cause unavailable") if match else None


def check_completion(check, peer, log):
    # Keep every scenario's strict verifier in charge of success. Surface the
    # input guard separately even in drivers whose verifier reports a short log.
    try:
        result = check(peer, log)
    except ReplayInterrupted:
        raise
    except ValueError as error:
        stop = guard_stop(log)
        if stop:
            step, reason = stop
            raise ValueError(f"Inspector proof failed. Input gate before {step} ({reason}).") from error
        raise
    need("MAGS_ENUM_FAILED" not in log, "Native Inspector reported failure after its proof")
    return result


class Refused(Exception):
    """One expected negative protocol reply from the opt-in pipeline fixture."""


class Peer:
    def __init__(self, out):
        self.root = out.resolve(strict=True) / "Inspector Enum Fixture"
        self.root.mkdir()
        self.bridge = self.root / "Library/AgentBridge"
        self.nonce = secrets.token_hex(16)
        self.identity = dict(projectPath=str(self.root), pid=os.getpid(), unityVersion="Inspector enum fixture")
        self.revision = 1
        self.seen = set()
        self.reads = []
        self.sets = []
        self.snapshots = 0
        for folder in (self.root / "Assets", self.bridge / "inbox", self.bridge / "outbox"):
            folder.mkdir(parents=True)
        (self.root / ".mags-disposable").touch(exist_ok=False)
        (self.root / ".mags-enum-fixture").write_text(self.nonce)

    def isolated(self):
        root = self.root
        for path in (root, root / "Assets", self.bridge / "inbox", self.bridge / "outbox",
                     root / ".mags-disposable", root / ".mags-enum-fixture"):
            need(path.resolve(strict=True) == path, "Fixture contains an unexpected link")
        need(not any((root / "Assets").iterdir()) and not (root / "ProjectSettings").exists()
             and not (root / ".git").exists() and not (root / ".mags-disposable").read_bytes()
             and (root / ".mags-enum-fixture").read_text() == self.nonce, "Changed fixture boundary")

    def state(self, expanded=False, snapshot=False):
        rev = self.revision
        item = dict(key=KEY, name="Route Settings", type="Fixture.RouteSettings",
                    hidden=False, missing=False, enabled=True, toggleable=False, removable=False)
        panel = dict(page=0, pages=1, count=1, components=[item], signature=str(rev) * 64)
        if expanded:
            panel["detail"] = dict(page=0, pages=1, key=KEY, properties=[
                dict(path="route", label="Route", depth=0, kind="enum", enumChoice=1, editable=True, reason="",
                     value=2 if rev == 3 else 0, options=list(FIRST if rev == 1 else SECOND)),
                dict(path="audience", label="Audience", depth=0, kind="summary", editable=False,
                     value="Local, High · 0x80000001", reason="Change individual flags in Unity."),
            ])
        obj = dict(id=SOURCE, scene=SCENE, name="Signal", depth=0, prefab=False)
        state = dict(epoch=EPOCH, fixtureNonce=self.nonce, activeScene=SCENE, dirty=rev == 3,
                     playing=False, paused=False, revision=rev, treeRevision=1, componentInspector=1,
                     selection=dict(**obj, parent="", position=[0, 0, 0], rotation=[0, 0, 0], scale=[1, 1, 1]),
                     # An unrelated Undo can move the Editor revision without
                     # changing this object's component/dirty-count stamp.
                     inspectorStamp="fixture-edited" if rev == 3 else "fixture", inspector=panel)
        if snapshot:
            state.update(rows=[obj], limited=False)
        return state

    def request(self, req, trace):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Duplicate request, wrong role or protocol")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(args == {}, "Unexpected handshake arguments")
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(req["command"] == "editor_objects" and req["timeoutMs"] == 6000, "Unexpected bridge operation")
        if same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(not self.snapshots, "Unexpected reconnect or second snapshot")
            self.snapshots += 1
            return self.state(snapshot=True)
        rows = events(trace)
        latest = rows[-1] if rows else {}
        if same(args, dict(action="status", editorEpoch=EPOCH, componentOverview=True)):
            if self.revision == 1 and latest.get("step") == "race":
                need(self.reads == [1] and latest["text"] == "Last" and latest["focus"] == "field",
                     "The draft must be open before the fixture reorders its options")
                self.revision = 2
            return self.state()
        ref = dict(action="inspect", id=SOURCE, key=KEY, page=0, propertyPage=0,
                   revision=self.revision, editorEpoch=EPOCH)
        if same(args, dict(**ref, op="read")):
            expected = {1: "open", 2: "reopen-component"}
            need(self.revision in expected and latest.get("step") == expected[self.revision]
                 and latest["focus"] == "pane" and latest["click"] is True
                 and self.reads == list(range(1, self.revision)), "Wrong component or repeated read")
            self.reads.append(self.revision)
            return self.state(expanded=True)
        need(self.reads == [1, 2] and self.revision == 2 and not self.sets
             and latest.get("step") == "apply" and latest["text"] == "Last"
             and latest["focus"] == "field" and latest["stale"] is False
             and same(args, dict(**ref, op="set", signature="2" * 64, path="route", value=2)),
             "Unreviewed write, stale menu, wrong index or flag mutation")
        self.sets.append(2)
        self.revision = 3
        return dict(self.state(expanded=True), componentEdited=True)


def verify(peer, log):
    peer.isolated()
    observed = events(log)
    need(peer.snapshots == 1 and peer.reads == [1, 2] and peer.sets == [2] and peer.revision == 3,
         "Expected exactly two reads and one new-index edit")
    need([e["step"] for e in observed] == STEPS and log.splitlines().count("MAGS_ENUM_DONE") == 1
         and "MAGS_ENUM_FAILED" not in log, "Missing, repeated or interrupted native replay")
    receipts = [line for line in log.splitlines() if line.startswith("MAGS_RECEIPT ")]
    need(len(receipts) == 3 and all(re.fullmatch(r'MAGS_RECEIPT "inspect" ok=true ms=\d+', line)
                                    for line in receipts), "Unexpected or failed desktop operation")
    names = [None, None, None, "Start", "First", "Start", "Last", None,
             "Start", "Last", "Last", "Last", None, None, "Start", "Last", None]
    for i, row in enumerate(observed):
        expanded = 2 <= i <= 9 or 13 <= i <= 16
        expected = dict(i=i, step=STEPS[i], revision=1 if i < 10 else 2 if i < 16 else 3,
                        dirty=i == 16, text=names[i], stale=i in (10, 11), refused=i == 11,
                        click=i in (1, 2, 5, 7, 8, 12, 13, 14), expanded=expanded,
                        focus="field" if names[i] else "pane", confirmed=i == 16,
                        value=(2 if i == 16 else 0) if expanded else None,
                        options=(FIRST if i < 10 else SECOND) if expanded else None)
        need(same(row, expected), f"Wrong focus, stale guard, ordered choices or result at {STEPS[i]}")
    return observed


def run(out, binary, hold_ms=0):
    run_peer(out, binary, hold_ms, Peer, verify, attached=False)


def run_peer(out, binary, hold_ms, peer_type, check, *, attached, scripts=False, fields=False, gradient=False, layers=False, curve=False, rendering=False, handoff=False, color=False, flags=False, rotation=False, render_edit=False, physics=False, prefab_mask=False, ui_child=False, urp_pair=None, audio_pair=False, element=False, particles=False):
    need(urp_pair in (None, "Light", "Camera"), "Choose a built-in Camera or Light")
    need(sum((attached, gradient, layers, curve, rendering, handoff, color, flags, rotation, render_edit, physics, prefab_mask, ui_child, urp_pair is not None, audio_pair, element, particles)) <= 1, 'Select only one Inspector replay')
    need(not fields or (attached and not scripts), "The field finder needs its own attached fixture")
    need(not scripts or attached, 'The script filter requires an attached-component fixture')
    binary = binary.resolve(strict=True)
    need(binary.is_file() and 0 <= hold_ms <= 3500, "Expected debug binary and hold of 0–3500 ms")
    out = out.resolve()
    out.mkdir(mode=0o700)
    peer = peer_type(out)
    prefs = str(peer.root / "Library/Preferences")
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs, LANG="en_US.UTF-8",
               LOCALAPPDATA=prefs, XDG_DATA_HOME=prefs, MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(peer.root),
               MAGS_CHECK_INPUT="inspector-enum", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_ENUM_NONCE=peer.nonce, MAGS_ENUM_HOLD_MS=str(hold_ms),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    if particles:
        env["MAGS_PARTICLE_PAIR"] = "1"
    if element:
        env["MAGS_ELEMENT_EDIT"] = "1"
    if audio_pair:
        env["MAGS_AUDIO_PAIR"] = "1"
    if urp_pair:
        env["MAGS_URP_PAIR"] = urp_pair
    if ui_child:
        env["MAGS_UI_CHILD"] = "1"
    if prefab_mask:
        env["MAGS_PREFAB_MASK"] = "1"
    if physics:
        env["MAGS_PHYSICS_EDIT"] = "1"
    if render_edit:
        env["MAGS_RENDERING_EDIT"] = "1"
    if flags:
        env["MAGS_SCRIPT_FLAGS"] = "1"
    if layers:
        env["MAGS_LAYER_MASK"] = "1"
    if gradient:
        env["MAGS_GRADIENT_VIEW"] = "1"
    if curve:
        env["MAGS_CURVE_VIEW"] = "1"
    if rotation:
        env["MAGS_ROTATION_VIEW"] = "1"
    if color:
        env["MAGS_COLOR_VIEW"] = "1"
    if handoff:
        env["MAGS_HANDOFF_VIEW"] = "1"
    if rendering:
        env["MAGS_RENDERING_VIEW"] = "1"
    if attached:
        env["MAGS_ATTACHED_FILTERS"] = "fields" if fields else "scripts" if scripts else "1"
    for key in ("DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "SYSTEMROOT"):
        if key in os.environ:
            env[key] = os.environ[key]

    def pulse():
        peer.isolated()
        publish(peer.bridge / "heartbeat.json",
                dict(**peer.identity, protocol=1, utcMs=time.time_ns() // 1_000_000))

    pulse()
    log = out / "input.log"
    with log.open("x") as output, subprocess.Popen([binary], env=env, cwd=out,
                                                   stdout=output, stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 65, "Native GPUI replay timeout")
                if now - last > .25:
                    pulse()
                    last = now
                for path in (peer.bridge / "inbox").glob("*.json"):
                    need(path.resolve(strict=True) == path and path.is_file(), "Unexpected mailbox link")
                    req = json.loads(path.read_text())
                    need(path.stem == req["id"], "Request ID mismatch")
                    try:
                        result = peer.request(req, log.read_text())
                    except Refused as error:
                        if not urp_pair:
                            raise
                        response = dict(protocol=1, id=req["id"], ok=False, error=str(error))
                    else:
                        response = dict(protocol=1, id=req["id"], ok=True, result=result)
                    path.unlink()
                    publish(peer.bridge / "outbox" / path.name, response)
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and not any((peer.bridge / "inbox").glob("*.json")), "Desktop failed or left a request")
    observed = check_completion(check, peer, log.read_text())
    with (out / "observations.json").open("x") as evidence:
        json.dump(dict(scope="native GPUI with synthetic peer", observations=observed,
                       reads=peer.reads, writes=peer.sets), evidence, indent=2)
    if particles:
        print(f"PASS native GPUI synthetic Inspector · {len(observed)} observations · both particle reviews · stale blocked · emitter and renderer in slots 8 and 9")
    elif element:
        print(f"PASS native GPUI synthetic Inspector · {len(observed)} observations · invalid and stale edits blocked · slot 10 · item 13 · one exact edit")
    elif audio_pair:
        print(f"PASS native GPUI synthetic Inspector · {len(observed)} observations · six audio reviews · stale action blocked · silent source and Echo · slots 8 and 9")
    elif urp_pair:
        print(f"PASS native GPUI synthetic Inspector · {urp_pair} · {len(observed)} observations · stale pipeline denied · one reviewed pair · slots 8 and 9")
    elif ui_child:
        print("PASS native GPUI synthetic Inspector · 15 observations · one empty child · Canvas pending separate review")
    elif prefab_mask:
        print("PASS native GPUI synthetic Inspector · 12 observations · 7 clicks · old review retired · one fresh prefab mask revert")
    elif layers:
        print("PASS native GPUI synthetic Inspector · 17 observations · 10 clicks · one fresh mask edit")
    elif physics:
        print("PASS native GPUI synthetic Inspector · 17 observations · 10 clicks · one fresh BoxCollider Include edit")
    elif render_edit:
        print("PASS native GPUI synthetic Inspector · 17 observations · 10 clicks · one fresh unsigned Renderer mask edit")
    elif flags:
        print("PASS native GPUI synthetic Inspector · 17 observations · 10 clicks · one fresh script flags edit")
    elif rotation:
        print("PASS native GPUI synthetic Inspector · raw and axis rotations · signed prior value · one fresh in-memory edit")
    elif color:
        print("PASS native GPUI synthetic Inspector · RGBA and stale alpha previews · two reads · one fresh in-memory edit")
    elif handoff:
        print("PASS native GPUI synthetic Inspector · exact duplicate slot · copy and handoff · six stale refusals · no external effects")
    elif rendering:
        print("PASS native GPUI synthetic Inspector · rendering layers · 3 hovers · one read · no edits")
    elif curve:
        print("PASS native GPUI synthetic Inspector · curve chart · 3 hovers · one read · no edits")
    elif gradient:
        print("PASS native GPUI synthetic Inspector · gradient swatches · 3 hovers · one read · no edits")
    elif fields:
        print("PASS native GPUI synthetic Inspector · field search · 12 observations · 6 reads · wrong row refused · no edits")
    elif scripts:
        print("PASS native GPUI synthetic Inspector · 12 observations · 8 reads · stale script assembly refused · no edits")
    elif attached:
        print("PASS native GPUI synthetic Inspector · 12 observations · 8 clicks · 8 reads · no edits")
    else:
        print("PASS native GPUI synthetic Inspector · 17 observations · 8 clicks · one fresh enum edit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Hold the open picker after the final row click")
    args = parser.parse_args()
    run(args.out, args.binary, args.hold_ms)
