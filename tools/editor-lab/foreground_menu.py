"""One guarded rotation on a copy of north117, no Unity launch or fallback.

Before opening a NEW Lab clone, install ReviewEvidence.cs under Assets/Editor
and the current bridge. Require empty .mags-disposable and .mags-foreground-menu.
Start the clean single North Pier scene. Use a fresh OUT outside Lab.

    python3 -Bu foreground_menu.py Lab OUT --pid PID --binary APP --allow-disposable-save

For a second CLEAN import of the same saved scene (no GUI or selection changes):

    python3 -Bu foreground_menu.py NEW/Lab CHECK --pid PID --verify-pair OUT

A failed or lost receipt always needs reconciliation. Never reuse that clone.
"""
import argparse
import json
import math
import os
from pathlib import Path
import re
import secrets
import struct
import subprocess
import threading
import time

from compound_review import Attached, graph, need, read, same, sha, store, vector, SCENE, PREFAB, LANTERN
from probe import call

PREFIX = "GlobalObjectId_V1-2-b22afe56fe4e24e77b2f0ea0dac1bf46-"
TARGET = PREFIX + "8276777273954396562-664965552"
OTHER = PREFIX + "8276777273954396562-237581290"
PIER = PREFIX + "533015516-0"
BASE = "e6e384f3e86a0ab5cf4ba704d3be15450aa3b65d886747ca0a236fce9c9fffad"
FIXED = {
    SCENE + ".meta": "e9cf00b5fc078bed3dea318e9dc1fae9c47212014c9a38b91acd6ca91d2c72ed",
    PREFAB: "03f434fda0399a35bdb603b15fb75042b224a3caf9a27dfa8874fec7b59d17fb",
    PREFAB + ".meta": "f108112913ab6b7aa9316d8083fb2aec184e4398468b4ef6b61778852f05fef4",
    "Assets/Editor/ReviewEvidence.cs": "e5357fe99460ad1f605da4bcba189ba881bda940e0e09a73f6c2f7b7031a7a99",
}
STATES = [("ready", 0, False), ("committed", 25, True), ("undone", 0, False),
          ("redone", 25, True), ("saved", 25, False)]


def guarded(root):
    need(root.resolve(strict=True) == root and root.name == "Lab"
         and not os.path.lexists(root / ".git")
         and all(read(root / f, 0) == b"" for f in (".mags-disposable", ".mags-foreground-menu")),
         "Expected an explicitly marked, unversioned North Pier clone")
    library = root / "Library"
    need(library.is_dir() and library.resolve(strict=True) == library, "Invalid Library")


def seal(root):
    guarded(root)
    hashes = {}
    total = 0
    for directory in ("Assets", "Packages", "ProjectSettings"):
        base = root / directory
        need(base.is_dir() and not base.is_symlink(), "Unexpected source directory")
        for path in sorted(base.rglob("*")):
            need(not path.is_symlink(), "Linked project source")
            name = path.relative_to(root).as_posix()
            if path.is_dir() or name == SCENE:
                continue
            data = read(path, 32 * 1024 * 1024)
            total += len(data)
            need(total <= 256 * 1024 * 1024 and len(hashes) < 8192, "Oversized clone")
            hashes[name] = sha(data)
    need(all(hashes.get(k) == v for k, v in FIXED.items()), "Unrecognized prefab, scene identity or observer")
    return sha(json.dumps(hashes, sort_keys=True).encode())


def exact_delta(before, after):
    """Read-only comparison of the two authored quaternion scalars, never an edit."""
    a, b = [data.splitlines(keepends=True) for data in (before, after)]
    need(len(a) == len(b), "The save added or removed unrelated scene records")
    owner, seen = None, set()
    expected = {b"w": (1, math.cos(math.radians(12.5))), b"y": (0, math.sin(math.radians(12.5)))}
    ref = b"    - target: {fileID: 1328058863711288659, guid: 6a8c4895aa17e4ae7b376a368eb7f204, type: 3}"
    for i, (old, new) in enumerate(zip(a, b)):
        if old.startswith(b"--- "):
            owner = old.rstrip()
        if old == new:
            continue
        need(i >= 2 and owner == b"--- !u!1001 &664965552" and a[i-2].rstrip() == ref,
             "Another scene item changed")
        prop = re.fullmatch(rb"      propertyPath: m_LocalRotation\.([wy])", a[i-1].rstrip())
        need(prop and prop[1] not in seen, "Unexpected or repeated serialized field")
        seen.add(prop[1])
        for line, want in zip((old, new), expected[prop[1]]):
            n = re.fullmatch(rb"      value: ([-+0-9.eE]+)\r?\n", line)
            need(n and abs(float(n[1]) - want) < 2e-5, "Wrong saved quaternion")
    need(seen == set(expected), "Incomplete saved rotation")


def hierarchy(s):
    rows = s["rows"]
    need(s["limited"] is False and len(rows) == len({row["id"] for row in rows}) == 47
         and all(r["scene"] == SCENE and r["id"].startswith(PREFIX) for r in rows)
         and [(i, r["id"], r["depth"], r["prefab"]) for i, r in enumerate(rows)
              if r["name"] in ("Pier", LANTERN)] == [(2, PIER, 0, False), (3, TARGET, 1, True), (11, OTHER, 1, True)],
         "Hierarchy, saved IDs or sibling order changed")
    return rows


def selected(s, degrees, dirty):
    obj = s["selection"]
    need(obj and obj["id"] == TARGET and obj["name"] == LANTERN and obj["scene"] == SCENE
         and obj["parent"] == PIER and obj["dirty"] is dirty and obj["prefab"] is True
         and obj["light"] == 3 and not obj.get("hierarchyIssue")
         # The bridge excludes default root Transform overrides. Prove the
         # actual property and owner from the saved bytes independently.
         and type(obj["overrides"]) is bool, "Wrong or protected prefab selection")
    vector(obj["position"], [1.4, 1.6, .9])
    vector(obj["scale"], [.7, 1, .45])
    vector(obj["rotation"], [0, degrees, 0], .003, euler=True)


class Peer(Attached):
    def send(self, command, **args):
        op = args.get("action", command)
        need(op in ("ping", "snapshot", "status", "select", "scene_graph", "console")
             and (op != "select" or args["id"] == TARGET and "select" not in self.steps),
             "Unexpected or repeated action")
        guarded(self.root)
        mb = self.root / "Library/AgentBridge"
        for d in (mb, mb / "inbox", mb / "outbox"):
            need(d.is_dir() and d.resolve(strict=True) == d, "Unexpected mailbox")
        beat = json.loads(read(mb / "heartbeat.json", 16384))
        self.identity(beat)
        need(beat["protocol"] == 1 and -1000 <= time.time_ns()//1_000_000 - beat["utcMs"] < 5000
             and beat["isCompiling"] is False and beat["isUpdating"] is False and not beat.get("busyJobId"),
             "Stale or busy Editor")
        if self.epoch:
            args["editorEpoch"] = self.epoch
        self.steps.append(op)
        return call(self.root, command, args, timeout=7)

    def selection_idle(self, receipt):
        # A freshly selected URP Light can stall the first Inspector repaint.
        # Observe the existing heartbeat only. No command or selection is retried.
        selected(receipt, 0, False)
        need(self.steps[-1:] == ["select"] and self.steps.count("select") == 1
             and self.epoch and receipt["epoch"] == self.epoch, "Unconfirmed selection")
        after = time.time_ns() // 1_000_000
        deadline = time.monotonic() + 30
        heartbeat = self.root / "Library/AgentBridge/heartbeat.json"
        stamps = []
        previous = None
        while time.monotonic() < deadline:
            guarded(self.root)
            beat = json.loads(read(heartbeat, 16384))
            self.identity(beat)
            stamp = beat["utcMs"]
            now = time.time_ns() // 1_000_000
            need(type(beat["protocol"]) is int and beat["protocol"] == 1
                 and beat["isCompiling"] is False and beat["isUpdating"] is False
                 and beat["busyJobId"] is None and type(stamp) is int
                 and (previous is None or stamp >= previous) and stamp <= now + 500,
                 "Selection wait lost its idle Editor")
            previous = stamp
            if stamp <= after or now - stamp >= 2500:
                stamps.clear()
            elif not stamps or stamp != stamps[-1]:
                if stamps and stamp - stamps[-1] >= 2500:
                    stamps.clear()
                stamps.append(stamp)
                if len(stamps) >= 3 and stamps[-1] - stamps[0] >= 1800:
                    # The following normal verify() rechecks the epoch by ping
                    # and compares the complete selection before starting GPUI.
                    return stamps
            time.sleep(.2)
        raise TimeoutError("Unity did not settle after selection. No gesture was issued.")

    def verify(self, degrees, dirty, tree=None, chosen=True):
        self.ping()
        snap = self.obj("snapshot", dirty)
        rows = hierarchy(snap)
        need(tree is None or rows == tree, "The ordered scene changed")
        poses = graph(self.send("scene_graph", includeComponents=True, includeFields=True,
                                maxDepth=16, maxNodes=128), [0, degrees, 0], dirty)
        status = self.obj("status", dirty)
        same(snap, status)
        if chosen:
            selected(status, degrees, dirty)
        return status, rows, poses

    def menu(self, command, expected):
        # Unity's editor-only helper consumes exactly one new request. Never
        # send a second action on timeout, stale object or changed revision.
        need(command in ("Undo", "Redo", "Reopen") and command not in self.steps,
             "Repeated menu operation")
        library = self.root / "Library"
        request, receipt = library / "check-scene-menu", library / "scene-menu-result"
        need(not os.path.lexists(request) and not os.path.lexists(receipt), "Pending menu evidence")
        actual = self.obj("status", expected["dirty"])
        same(expected, actual)
        need(actual["treeRevision"] == expected["treeRevision"]
             and (command != "Reopen" or actual["dirty"] is False), "Hierarchy or saved scope changed")
        temp = library / ("menu-" + secrets.token_hex(16))
        store(library, temp.name, command.encode())
        self.steps.append(command)
        temp.rename(request)
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            if receipt.exists() and receipt.stat().st_size:
                need(read(receipt, 128) == (command + ":True").encode()
                     and not os.path.lexists(request), "Menu operation failed or was ambiguous")
                receipt.unlink()
                return
            time.sleep(.035)
        raise TimeoutError("Unconfirmed Unity menu command. Reconcile this clone before continuing.")


class Trace:
    def __init__(self):
        self.states, self.events, self.receipts = [], [], []
        self.moves, self.stream, self.ring, self.release = 0, None, None, None
        self.proposals = []

    def check_stream(self, row, *, initial=False):
        # Camera generation zero is the first authenticated GPUI connection.
        # A reconnect increments it, invalidating the entire in-flight proof.
        stream = row.get("stream")
        need(type(stream) is int and 0 <= stream < 2**64, "Expected a u64 camera generation")
        if initial:
            self.stream = stream
        need(stream == self.stream, "Camera generation changed during replay")

    @staticmethod
    def check_paint(row):
        need(all(type(row.get(k)) is int and 0 < row[k] < 2**64 for k in ("seq", "projection"))
             and type(row.get("age")) is int and 0 <= row["age"] <= 250,
             "Missing or stale painted Scene projection")

    def accept(self, line):
        need(not line.startswith(("MAGS_FOREGROUND_FAILED", "MAGS_INPUT_TIMEOUT")), "Native replay rejected a guard")
        if line.startswith("MAGS_RECEIPT "):
            match = re.fullmatch(r'MAGS_RECEIPT "(begin|commit|save|snapshot|inspect)" ok=true ms=(\d+)', line)
            need(match, "Unexpected action or failed receipt")
            if match[1] in ("snapshot", "inspect"):
                return
            self.receipts.append({"action": match[1], "ms": int(match[2])})
            self.events.append(match[1])
        elif line.startswith("MAGS_FOREGROUND_RING "):
            self.ring = row = json.loads(line.split(" ", 1)[1])
            self.check_stream(row)
            self.check_paint(row)
            need(self.states and row["projection"] == self.states[0]["projection"]
                 and row["seq"] >= self.states[0]["seq"] and row["axis"] == 1
                 and all(math.isfinite(row[k]) for k in ("x", "y")), "Wrong or stale painted handle")
            self.events.append("ring")
        elif line.startswith("MAGS_PROPOSAL "):
            need(self.events == ["ready", "ring", "begin"] and re.fullmatch(r"MAGS_PROPOSAL 2 1 \d+", line),
                 "Wrong or unowned drag proposal")
            stamp = int(line.rsplit(" ", 1)[1])
            need(0 < stamp < 2**64 and (not self.proposals or self.proposals[-1] < stamp),
                 "Repeated or regressing proposal")
            self.proposals.append(stamp)
            self.moves += 1
        elif line.startswith("MAGS_FOREGROUND_RELEASE "):
            self.release = row = json.loads(line.split(" ", 1)[1])
            need(type(row.get("previewAck")) is int and row["previewAck"] in self.proposals,
                 "Missing or foreign preview acknowledgement")
            need(row["active"] is True and row["preview"] is True and row["moves"] == self.moves == 50
                 and row["revision"] == self.states[0]["revision"] and row["axis"] == 1
                 and abs(row["value"] - 25) < .001, "Unexpected release or missing displacement")
            self.events.append("release")
        elif line.startswith("MAGS_FOREGROUND "):
            row = json.loads(line.split(" ", 1)[1])
            need(len(self.states) < len(STATES), "Extra history state")
            step, degrees, dirty = STATES[len(self.states)]
            self.check_stream(row, initial=not self.states)
            self.check_paint(row)
            if self.states:
                need(self.ring and row["seq"] > max(self.ring["seq"], self.states[-1]["seq"])
                     and row["projection"] > self.states[-1]["projection"],
                     "A later pose reused a prior Scene frame or handle projection")
            need(row["step"] == step and row["id"] == TARGET and row["active"] is True
                 and row["angle"] == degrees and row["dirty"] is dirty
                 and type(row["revision"]) is int and row["revision"] > (self.states[-1]["revision"] if self.states else 0),
                 "Changed selection, stream, foreground, revision or pose")
            self.states.append(row)
            self.events.append(step)
        else:
            return
        sequence = ["ready", "ring", "begin", "release", "commit", "committed", "undone", "redone", "save", "saved"]
        need(self.events == sequence[:len(self.events)], "Stale, repeated or missing native operation")
        if self.events[-1] in {s[0] for s in STATES}:
            return self.states[-1]

    def complete(self):
        need(len(self.states) == len(STATES) and self.events[-1] == "saved", "Incomplete foreground history")
        return dict(records=self.states, release=self.release, ring=self.ring, receipts=self.receipts)


KNOWN_INPUT_WARNING = "d7749d400f27f3c5d3bbe9bbd61c55209e8983c37312c3045c7863c540ffbe6d"


def console_report(entries):
    hashes = [sha(e["message"].encode()) for e in entries if e["level"] == "warning"]
    return {"knownInputManagerWarnings": hashes.count(KNOWN_INPUT_WARNING),
            "otherWarningHashes": [h for h in hashes if h != KNOWN_INPUT_WARNING],
            "errors": [sha(e["message"].encode()) for e in entries if e["level"] != "warning"],
            "limited": len(entries) >= 2000}


def console(peer, out, phase):
    report = console_report(peer.send("console", minLevel="warning", limit=2000)["entries"])
    store(out, f"console-{phase}.json", json.dumps(report, indent=2).encode())
    print("CONSOLE", phase, report, flush=True)
    need(not report["limited"] and not report["errors"] and not report["otherWarningHashes"],
         "Unexpected Console results. Inspect the separate local report.")
    return report


def capture(helper, pid, out, label, env):
    path = out / (label + ".png")
    need(not os.path.lexists(path), "Existing capture")
    subprocess.run([helper, str(pid), path], cwd=out, timeout=4, check=True,
                   env={k: env[k] for k in ("PATH", "HOME", "LANG")},
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    data = read(path, 16 * 1024 * 1024)
    need(data.startswith(b"\x89PNG\r\n\x1a\n") and data[12:16] == b"IHDR"
         and min(struct.unpack(">II", data[16:24])) >= 300, "Expected a native window PNG")
    return sha(data)


def replay(args, peer, out, tree, start, original):
    root = peer.root
    token = secrets.token_hex(16)
    app = args.binary.resolve(strict=True)
    helper = args.capture_helper.resolve(strict=True) if args.capture_helper else None
    env = dict(HOME=str(out), XDG_CONFIG_HOME=str(out / "preferences"), LANG="en_US.UTF-8",
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="foreground-menu", MAGS_FOREGROUND_SAVE="1",
               MAGS_FOREGROUND_PID=str(peer.pid), MAGS_FOREGROUND_EPOCH=peer.epoch,
               MAGS_FOREGROUND_REVISION=str(start["revision"]), MAGS_FOREGROUND_RUN=token)
    trace, captures, observations = Trace(), {}, []
    with (out / "input.log").open("x") as log, subprocess.Popen(
            [app], cwd=out, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            errors="replace") as child:
        timer = threading.Timer(95, child.kill)
        timer.start()
        try:
            for line in child.stdout:
                if not line.startswith(("MAGS_FOREGROUND", "MAGS_RECEIPT", "MAGS_PROPOSAL", "MAGS_INPUT_TIMEOUT")):
                    continue
                log.write(line.replace(str(root), "<Lab>").replace(str(out), "<evidence>"))
                log.flush()
                row = trace.accept(line.rstrip())
                if not row:
                    continue
                step = row["step"]
                print("GPUI", step, flush=True)
                if helper and step in ("ready", "redone"):
                    captures[step] = capture(helper, child.pid, out, step, env)
                current, _, poses = peer.verify(row["angle"], row["dirty"], tree)
                need(current["revision"] == row["revision"], "Stale GPUI state")
                observations.append(dict(step=step, revision=current["revision"], rotations=poses,
                                         overrides=current["selection"]["overrides"], dirty=current["dirty"]))
                if step in ("undone", "redone", "saved"):
                    prior = observations[0 if step == "undone" else 1]
                    need(observations[-1]["overrides"] == prior["overrides"],
                         "Prefab override status did not restore")
                if step == "saved":
                    break
                need(seal(root) == original and sha(read(root / SCENE)) == BASE,
                     "Project input changed before explicit save")
                if step in ("ready", "redone"):
                    if step == "ready":
                        same(start, current)
                    phase = "press" if step == "ready" else "save"
                    verify = peer.obj("status", row["dirty"])
                    same(current, verify)
                    need(verify["treeRevision"] == current["treeRevision"], "Late hierarchy change")
                    store(root / "Library", f"foreground-{token}-{phase}", str(row["revision"]).encode())
                else:
                    peer.menu("Undo" if step == "committed" else "Redo", current)
            for line in child.stdout:
                if line.startswith(("MAGS_FOREGROUND", "MAGS_RECEIPT", "MAGS_PROPOSAL", "MAGS_INPUT_TIMEOUT")):
                    trace.accept(line.rstrip())
            need(child.wait(timeout=5) == 0, "Desktop did not finish")
        finally:
            timer.cancel()
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
    return {**trace.complete(), "captures": captures, "observations": observations}


def validate_pair(pair, root):
    evidence = json.loads(read(pair / "verified.json"))
    before, after = [read(pair / f) for f in ("before.unity", "after.unity")]
    need(evidence["mode"] == "foreground" and sha(before) == BASE and after == read(root / SCENE)
         and evidence["hashes"] == {"before.unity": BASE, "after.unity": sha(after),
                                    "scene.meta": FIXED[SCENE + ".meta"]}
         and read(pair / "scene.meta") == read(root / (SCENE + ".meta")), "Wrong saved pair")
    exact_delta(before, after)
    trace = Trace()
    for line in read(pair / "input.log").decode().splitlines():
        trace.accept(line)
    need(all(evidence[k] == v for k, v in trace.complete().items()), "Changed native evidence")
    return evidence


def run(args):
    root = args.lab.resolve(strict=True)
    out = args.out.resolve()
    guarded(root)
    need(args.pid > 0 and root not in out.parents and out != root, "Expected an external evidence directory")
    for name in ("check-scene-menu", "scene-menu-result"):
        need(not os.path.lexists(root / "Library" / name), "An earlier menu action needs reconciliation")
    package = Path("Packages/com.studio.agentbridge/Editor")
    source = Path(__file__).resolve().parents[2] / "crates/studio-templates/bundle"
    for suffix in ("Core/Bridge.cs", "Commands/EditorObjects.cs", "Commands/EditorTransformPreview.cs",
                   "Commands/ViewportCommand.cs"):
        need(read(root / package / suffix) == read(source / package / suffix), "Bridge source differs from the replay")
    original = seal(root)
    before = read(root / SCENE)
    if args.verify_pair:
        evidence = validate_pair(args.verify_pair.resolve(strict=True), root)
    else:
        need(args.allow_disposable_save and args.binary and sha(before) == BASE,
             "Fresh north117 scene, binary and explicit disposable save required")
        need(not any((root / "Library").glob("foreground-*-*")), "Already issued a foreground run")
    out.mkdir(mode=0o700)
    peer = Peer(root, args.pid)
    initial_console = console(peer, out, "before")
    initial, tree, poses = peer.verify(25 if args.verify_pair else 0, False, chosen=False)
    if args.verify_pair:
        need(peer.epoch != evidence["epoch"] and peer.pid != evidence["pid"]
             and sha(json.dumps(tree, sort_keys=True).encode()) == evidence["orderedRows"]
             and sha(before) == evidence["hashes"]["after.unity"] and read(root / SCENE) == before,
             "Expected an independently imported clean 47-row copy")
        report = dict(mode="independent import", sceneSha256=sha(before), rows=len(tree), rotations=poses)
    else:
        store(out, "before.unity", before)
        store(out, "scene.meta", read(root / (SCENE + ".meta")))
        receipt = peer.obj("select", False, id=TARGET, revision=initial["revision"])
        stamps = peer.selection_idle(receipt)
        start, _, _ = peer.verify(0, False, tree)
        same(receipt, start)
        need(start["treeRevision"] == receipt["treeRevision"] and start["assetRevision"] == receipt["assetRevision"],
             "Hierarchy or assets changed after selection")
        store(out, "selection-idle.json", json.dumps(dict(heartbeats=stamps, revision=start["revision"],
              treeRevision=start["treeRevision"], epochSha=sha(peer.epoch.encode())), indent=2).encode())
        need(seal(root) == original and read(root / SCENE) == before, "Selection changed project input")
        report = replay(args, peer, out, tree, start, original)
        saved = read(root / SCENE)
        exact_delta(before, saved)
        need(seal(root) == original, "Unexpected non-scene source change")
        store(out, "after.unity", saved)
        final, _, _ = peer.verify(25, False, tree)
        need(final["revision"] == report["records"][-1]["revision"], "Changed since saved observation")
        peer.menu("Reopen", final)
        time.sleep(.7)
        reopened, _, poses = peer.verify(25, False, tree, chosen=False)
        need(read(root / SCENE) == saved, "Saved scene changed on reopen")
        report.update(mode="foreground", observer=False, other=OTHER, reopened=poses,
                      rows=len(tree), orderedRows=sha(json.dumps(tree, sort_keys=True).encode()),
                      hashes={"before.unity": BASE, "after.unity": sha(saved),
                              "scene.meta": FIXED[SCENE + ".meta"]})
    need(seal(root) == original, "Source or metadata changed")
    report.update(consoleBefore=initial_console, consoleAfter=console(peer, out, "after"),
                  pid=peer.pid, epoch=peer.epoch, sourceSha256=original)
    store(out, "verified.json", json.dumps(report, indent=2).encode())
    print("PASS", report["mode"], "saved exact local Y, intact sibling, clean and 47 unchanged saved IDs")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--capture-helper", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--allow-disposable-save", action="store_true")
    mode.add_argument("--verify-pair", type=Path)
    run(parser.parse_args())
