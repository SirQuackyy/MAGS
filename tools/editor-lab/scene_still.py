"""Drive real Scene controls against a synthetic, strictly read-only protocol-1 peer.

Only a development desktop is launched. Handoff is consumed before OS activation.
Use two separate commands to exercise this replay and the live split Play gate.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from hierarchy_groups import publish
from review_inputs import need
from story_camera import revision
from story_scrub import snapshot

CASES = ("legacy", "saved", "missing", "retired")
STEPS = ("show", "inspect", "split", "game", "return", "open", "hide", "done")
PREFIX = "MAGS_STILL_INPUT "
SCENE = "Assets/Still.unity"
EPOCH = "still-test"
HANDOFF = "Fixture handoff verified · activation suppressed"
CHANGED = "Editor changed. Reconnect before switching."


class Peer:
    def __init__(self, root, case):
        need(case in CASES, "Unknown fallback case")
        self.root, self.case = root, case
        self.identity = dict(projectPath=str(root), pid=os.getpid(), unityVersion="Still fixture", protocol=1)
        self.seen = set()
        self.actions = []

    def answer(self, req):
        key, cmd, args = req["id"], req["command"], req["args"]
        need(key and key not in self.seen and req["role"] == "studio" and req["protocol"] == 1,
             "Repeated or unscoped request")
        self.seen.add(key)
        need(len(self.seen) <= 300, "Unbounded mailbox traffic")
        legacy = self.case == "legacy"
        if cmd == "ping":
            need(args == {} and self.actions.count("ping") < 2, "Unexpected handshake")
            if self.actions:
                need(("scene_graph" if legacy else "snapshot") in self.actions, "Unexpected reconnect")
            self.actions.append("ping")
            if legacy:
                return dict(**self.identity, commands=["ping", "scene_graph", "play_mode", "screenshot"])
            changed = self.case == "retired" and self.actions.count("ping") == 2
            return dict(**self.identity, commands=["ping", "editor_objects"], epoch="next" if changed else EPOCH)

        need(self.actions and self.actions[0] == "ping", "Missing initial handshake")
        if legacy:
            if cmd == "scene_graph":
                need(self.actions == ["ping"] and args == {"includeComponents": False}, "Unexpected hierarchy")
                self.actions.append(cmd)
                return dict(roots=[dict(name="Fixture", children=[])],
                            scenes=[dict(isActive=True, isDirty=False, path=SCENE)])
            if cmd == "play_mode":
                need(args == {"action": "status"}, "Only status queries allowed")
                self.actions.append("status")
                return dict(isPlaying=False, isPaused=False)
            need(cmd == "screenshot" and args == {"view": "camera", "width": 1280, "height": 720}
                 and cmd not in self.actions and "scene_graph" in self.actions and self.actions.count("ping") == 1,
                 "Unexpected command or repeated screenshot")
            self.actions.append(cmd)
            return dict(path=str(self.root/"Library/AgentBridge/shots/camera.png"))

        need(cmd == "editor_objects" and args.get("editorEpoch") == EPOCH, "Unsupported command or changed epoch")
        state = dict(activeScene=SCENE, dirty=False, playing=False, paused=False, revision=1, treeRevision=1, epoch=EPOCH)
        if args == {"editorEpoch": EPOCH, "action": "snapshot"}:
            need(self.actions == ["ping"], "Repeated snapshot")
            self.actions.append("snapshot")
            return dict(**state, rows=[dict(id="item", scene=SCENE, name="Fixture", depth=0, prefab=False)], limited=False)
        need(args == {"editorEpoch": EPOCH, "action": "status", "componentOverview": True}
             and "snapshot" in self.actions, "Only status polls allowed")
        self.actions.append("status")
        return state


def verify(case, trace, actions):
    need(case in CASES, "Unknown case")
    lines = [line for line in trace.splitlines() if line.startswith("MAGS_STILL_")]
    legacy = case == "legacy"
    want = ["ping", "scene_graph", "screenshot", "ping"] if legacy else ["ping", "snapshot", "ping"]
    need([x for x in actions if x != "status"] == want, "Unexpected requests or missing handoff")
    need(not any(x in trace for x in ("panicked at", "MAGS_INPUT_GUARD", "MAGS_INPUT_TIMEOUT")),
         "Input fixture failed")
    need(lines and lines.pop() == "MAGS_STILL_DONE", "Incomplete native run")
    if case != "retired":
        need(len(lines) > 6 and lines.pop(6) == "MAGS_STILL_HANDOFF verified", "Handoff out of sequence or absent")
    need(len(lines) == len(STEPS) and all(x.startswith(PREFIX) for x in lines), "Unexpected native event")
    observations = []
    for step, line in zip(STEPS, lines):
        row = json.loads(line.removeprefix(PREFIX))
        missing = case == "missing" and step != "show"
        visible = case != "missing" and step not in ("show", "done")
        surface = ("missing" if missing else "camera" if visible and legacy else "saved" if visible else "empty")
        expected = dict(step=step, surface="fallback-" + surface, split=step in ("game", "return"), modern=not legacy,
                        visible=visible, live=visible and legacy, saved=visible and not legacy, missing=missing,
                        button="Hide still" if visible else "Still" if legacy else "Saved still", open=True,
                        requests=int(step in ("hide", "done")), capture=False, play=False, dirty=False, freshGame=False,
                        handoff=(CHANGED if case == "retired" else HANDOFF) if step == "hide" else None)
        need(type(row) is dict and row == expected and all(type(row[k]) is type(v) for k, v in expected.items()),
             f"Wrong fallback or unexpected input before {step}")
        observations.append(row)
    return observations


def run(out, binary, png, case, hold):
    root = out / case / "Project"
    bridge = root / "Library/AgentBridge"
    for folder in (bridge/"inbox", bridge/"outbox", bridge/"shots", root/"Assets"):
        folder.mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-still-fixture"):
        (root/marker).touch(exist_ok=False)
    shots = bridge / "shots"
    if case != "missing":
        (shots/"camera.png").write_bytes(png)
    (shots/"broken.png").write_bytes(b"invalid capture")
    before = snapshot(shots)
    peer = Peer(root, case)
    prefs = str(root.parent / "preferences")
    env = dict(HOME=str(root.parent), XDG_CONFIG_HOME=prefs, APPDATA=prefs, PATH="/usr/bin:/bin",
               LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="scene-still", MAGS_DISABLE_STREAM="1", MAGS_STILL_CASE=case,
               MAGS_STILL_PID=str(os.getpid()), MAGS_STILL_HOLD=str(hold),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    def pulse():
        publish(bridge/"heartbeat.json", dict(**peer.identity, utcMs=time.time_ns()//1_000_000))

    pulse()
    log = root.parent/"input.log"
    with log.open("x") as handle, subprocess.Popen([binary], env=env, cwd=root.parent, stdout=handle,
                                                    stderr=subprocess.STDOUT) as proc:
        try:
            (root.parent/"app.pid").write_text(f"{proc.pid}\n")
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 38 + hold, "Desktop replay timeout")
                if now - last > .12:
                    pulse()
                    last = now
                for request in (bridge/"inbox").glob("*.json"):
                    need(not request.is_symlink() and request.stat().st_size <= 64*1024, "Invalid mailbox request")
                    req = json.loads(request.read_text())
                    need(request.stem == req["id"], "Mismatched request")
                    result = peer.answer(req)
                    request.unlink()
                    publish(bridge/"outbox"/request.name,
                            dict(protocol=1, id=req["id"], ok=True, durationMs=1, result=result))
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and log.stat().st_size <= 8_000_000, "Desktop failed")
    need(not any((bridge/"inbox").iterdir()) and not any((root/"Assets").iterdir())
         and not (root/"ProjectSettings").exists() and not any(p.is_symlink() for p in shots.iterdir())
         and before == snapshot(shots), "Unexpected edit, leftover request or fixture mutation")
    rows = verify(case, log.read_text(), peer.actions)
    data = dict(case=case, scope="Native GPUI, synthetic peer and suppressed activation, no live gameplay",
                actions=peer.actions, steps=rows, handoffVerified=case != "retired", captureUnchanged=True)
    with (root.parent/"verified.json").open("x") as f:
        print(json.dumps(data, indent=2), file=f)
    print(f"PASS {case} · {len(rows)} GPUI observations · {peer.actions.count('screenshot')} screenshots", flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out", type=Path)
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--still", required=True, type=Path)
    p.add_argument("--hold-seconds", type=int, default=2)
    p.add_argument("--case", action="append", choices=CASES)
    args = p.parse_args()
    cases = args.case or CASES
    need(len(set(cases)) == len(cases) and 1 <= args.hold_seconds <= 12, "Duplicate case or invalid hold")
    need(not os.path.lexists(args.out), "Use a fresh output directory")
    need(args.still.is_file() and not args.still.is_symlink() and args.still.stat().st_size <= 16*1024*1024,
         "Use a small local fixture PNG")
    saved = revision(args.still)
    need(saved[1].startswith(b"\x89PNG\r\n\x1a\n"), "Not a PNG")
    args.out.mkdir()
    for case in cases:
        run(args.out.resolve(), args.binary.resolve(strict=True), saved[1], case, args.hold_seconds)
    need(revision(args.still) == saved, "Source fixture changed")
