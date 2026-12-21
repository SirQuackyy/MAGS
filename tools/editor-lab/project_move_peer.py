"""A disposable synthetic protocol-1 peer for Move. Never accepts an existing project."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import struct
import subprocess
import time
import zlib

from hierarchy_groups import publish
from review_inputs import need

EPOCH = "project-move-offline"
VERSION = "Project move fixture"
SOURCE = "Assets/01 Amber.png"
TAKEN = "Assets/02 Occupied.png"
DRAFT = "Assets/03 Signal.png"
FINAL = "Assets/04 Glow.png"
GUID = "1" * 32
STEPS = ("ctrl-5 select focus-field wrong-f2 focus-pane f2 collision-path collision-review "
         "edited-path draft-review hold-old escape new-form final-path final-review "
         "release-old guard accept receipt finish").split()
REQUESTS = [("collision-review", TAKEN), ("draft-review", DRAFT), ("final-review", FINAL)]


def png(byte):
    def chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(bytes([0, byte, 50, 10, 255]))) + chunk(b"IEND", b""))


def metadata(guid, variant="A"):
    return f"guid: {guid}\nopaque test importer {variant}\n".encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def rows(trace):
    return [json.loads(s.removeprefix("MAGS_MOVE_OFFLINE ")) for s in trace.splitlines()
            if s.startswith("MAGS_MOVE_OFFLINE ")]


def initial():
    return {SOURCE: png(255), SOURCE + ".meta": metadata(GUID),
            TAKEN: png(10), TAKEN + ".meta": metadata("2" * 32)}


class Peer:
    def __init__(self, out, drift):
        root = out.resolve(strict=True) / "Project Move Fixture"
        root.mkdir()
        self.root = root
        self.bridge = root / "Library/AgentBridge"
        self.nonce = secrets.token_hex(16)
        self.identity = dict(pid=os.getpid(), unityVersion=VERSION, projectPath=str(root))
        self.drift = drift
        self.seen = set()
        self.plans = []
        self.pending = None
        self.moves = []
        self.snapshots = 0
        for folder in (root / "Assets", self.bridge / "inbox", self.bridge / "outbox"):
            folder.mkdir(parents=True)
        (root / ".mags-disposable").touch()
        (root / ".mags-offline-move").write_text(self.nonce)
        for path, data in initial().items():
            with (root / path).open("xb") as handle:
                handle.write(data)

    def check(self, moved):
        root = self.root
        need(root.resolve(strict=True) == root and not (root / "Assets").is_symlink()
             and (root / ".mags-disposable").is_file() and (root / ".mags-offline-move").read_text() == self.nonce
             and not (root / "ProjectSettings").exists() and not (root / ".git").exists(),
             "Changed fixture boundary")
        expected = initial()
        if moved:
            expected[FINAL] = expected.pop(SOURCE)
            expected[FINAL + ".meta"] = expected.pop(SOURCE + ".meta")
            if self.drift:
                expected[FINAL + ".meta"] = metadata(GUID, "B")
        files = list((root / "Assets").iterdir())
        need(len(files) == len(expected) and all(p.is_file() and not p.is_symlink() and p.stat().st_nlink == 1
             and p.relative_to(root).as_posix() in expected
             and p.read_bytes() == expected[p.relative_to(root).as_posix()] for p in files),
             "Unexpected file, source, importer or collision changed")

    def request(self, req, trace):
        need(req["id"] not in self.seen and req["protocol"] == 1 and req["role"] == "studio",
             "Repeated request or unexpected protocol or role")
        self.seen.add(req["id"])
        args = req["args"]
        if req["command"] == "ping":
            need(args == {}, "Extra handshake parameters")
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects"])
        need(req["command"] == "editor_objects" and args.get("editorEpoch") == EPOCH
             and req["timeoutMs"] == 6000, "Unexpected operation or stale epoch")
        state = dict(epoch=EPOCH, playing=False, paused=False, dirty=False, revision=1,
                     activeScene="", selection=None, treeRevision=1, assetRevision=1,
                     assetReceipt=2, assetMoves=True, fixtureNonce=self.nonce)
        if args == dict(action="snapshot", editorEpoch=EPOCH):
            self.snapshots += 1
            return dict(**state, rows=[], limited=False)
        if args == dict(action="status", editorEpoch=EPOCH, componentOverview=True):
            return state
        events = rows(trace)
        need(events and events[-1]["active"] is True and not self.moves, "Unauthorized or repeated move")
        event = events[-1]
        self.check(False)
        if args.get("action") == "assetPlan":
            need(len(self.plans) < len(REQUESTS), "Repeated review")
            step, target = REQUESTS[len(self.plans)]
            need(event["step"] == step and event["focus"] == "edit" and event["selected"] == SOURCE
                 and args == dict(action="assetPlan", source=SOURCE, destination=target, guid=GUID,
                                  sha256=sha(png(255)), editorEpoch=EPOCH), "Wrong plan or focus")
            self.pending = None
            self.plans.append(target)
            if target == TAKEN:
                return None
            plan = dict(source=SOURCE, destination=target, guid=GUID, sha256=sha(png(255)),
                        importer=sha(metadata(GUID)), dependencies="d" * 32, folder="Assets", epoch=EPOCH)
            self.pending = dict(token=secrets.token_hex(16), plan=plan)
            return self.pending
        need(self.pending and self.pending["plan"]["destination"] == FINAL
             and event["step"] == "accept" and event["focus"] == "pane"
             and event["selected"] == SOURCE and event["review"] == FINAL
             and args == dict(action="assetMove", editorEpoch=EPOCH, **self.pending),
             "Stale, edited or unapproved confirmation")
        self.pending = None
        self.moves.append(FINAL)
        # Only these four constant names in this newly created, verified
        # fixture are involved. Never use a supplied path as a move target.
        for suffix in ("", ".meta"):
            source, dest = self.root / (SOURCE + suffix), self.root / (FINAL + suffix)
            data = metadata(GUID, "B") if self.drift and suffix else source.read_bytes()
            with dest.open("xb") as handle:
                handle.write(data)
            source.unlink()
        self.check(True)
        # Deliberately return the original digest even in drift mode. A
        # desktop that trusts the receipt without checking disk must fail.
        return dict(path=FINAL, guid=GUID, sha256=sha(png(255)), importer=sha(metadata(GUID)), epoch=EPOCH)


def verify(peer, trace):
    need("MAGS_MOVE_OFFLINE_FAILED" not in trace, "Native guard stopped the replay")
    events = rows(trace)
    need([v["step"] for v in events] == STEPS, "Missing, reordered or repeated event")
    need(peer.snapshots == 1 and peer.plans == [TAKEN, DRAFT, FINAL] and peer.moves == [FINAL]
         and peer.pending is None, "Unexpected planning, confirmation or replay")
    peer.check(True)
    for i, event in enumerate(events):
        step = STEPS[i]
        expected = "prompt" if i in (3, 4) else "edit" if i in (6, 7, 8, 9, 13, 14) else "pane"
        selected = SOURCE if 2 <= i <= 17 else FINAL if i >= 18 and not peer.drift else None
        review = DRAFT if i in (10, 11) else FINAL if 15 <= i <= 17 else None
        form = 6 <= i <= 11 or 13 <= i <= 17
        need(event["i"] == i and event["active"] is True and event["focus"] == expected
             and event["selected"] == selected and event["review"] == review and event["form"] is form
             and event["busy"] is False and event["dirty"] is False, f"Wrong review or focus at {step}")
        need(event["collision"] is (i in (8, 9)), f"Wrong collision notice at {step}")
        if i >= 18:
            need(event["confirmed"] is (not peer.drift) and event["unconfirmed"] is peer.drift,
                 "Receipt did not match retained importer")
    first, second = events[10], events[15]
    need(first["generation"] != second["generation"] and first["field"] != second["field"]
         and first["hit"] == second["hit"] and first["hit"] is not None,
         "Old and new controls did not overlap or were not distinct")
    need(all(events[i]["generation"] == second["generation"] for i in (16, 17)),
         "Stale mouse release changed the replacement review")
    return events


class PivotPeer(Peer):
    """Exercise the local image guide against a disposable copy. All mutations are refused."""
    def __init__(self, out, image):
        need(image.is_file() and not image.is_symlink() and 0 < image.stat().st_size <= 8 << 20,
             "Expected a small local PNG")
        data = image.read_bytes()
        need(data.startswith(b"\x89PNG\r\n\x1a\n") and len(data) <= 8 << 20, "Expected PNG data")
        super().__init__(out, False)
        self.expected = initial()
        self.expected[SOURCE] = data
        (self.root / SOURCE).write_bytes(data)

    def request(self, req, trace):
        need(req["command"] == "ping" or req["args"].get("action") in {"snapshot", "status"},
             "Pivot draft attempted to contact an importer")
        return super().request(req, trace)

    def verify_pivot(self, trace):
        need("MAGS_MOVE_OFFLINE_FAILED" not in trace and self.snapshots == 1 and not self.plans
             and not self.moves and self.pending is None, "Unexpected request for a draft pivot")
        events = [json.loads(line.split(" ", 1)[1]) for line in trace.splitlines()
                  if line.startswith("MAGS_PIVOT ")]
        expected = [("project-pivot", None), ("pivot-image", [.5, .5]), ("pivot-feet", [.25, .75]),
                    ("pivot-center", [.5, 0]), ("pivot-done", [.5, .5]), ("closed", None)]
        need(len(events) == len(expected), "Incomplete pivot gesture")
        for row, (step, value) in zip(events, expected):
            need(row["step"] == step and
                 (row["value"] is None if value is None else
                  isinstance(row["value"], list) and len(row["value"]) == 2
                  and all(type(a) in (float, int) and abs(a - b) < .001 for a, b in zip(row["value"], value))),
                 "Pivot coordinates or ordering changed")
        paths = list((self.root / "Assets").iterdir())
        need(len(paths) == len(self.expected) and all(not p.is_symlink() and p.is_file()
             and p.stat().st_nlink == 1 and self.expected.get(p.relative_to(self.root).as_posix()) == p.read_bytes()
             for p in paths), "Source changed during pivot preview")
        return dict(scope="GPUI local draft, no importer, simulated read-only bridge",
                    events=events, unchanged=len(paths), sourceHash=sha(self.expected[SOURCE]))


class FolderPeer(Peer):
    """Only snapshot, status and ping are valid. A draft must never request a plan."""
    def __init__(self, out):
        super().__init__(out, False)
        directory = self.root / "Assets/Props"
        directory.mkdir()
        (directory / "Marker.png").write_bytes(png(50))
        (directory / "Marker.png.meta").write_bytes(metadata("3" * 32))

    def request(self, req, trace):
        need(req["command"] == "ping" or req["args"].get("action") in {"snapshot", "status"},
             "Drop attempted to plan or mutate an asset")
        return super().request(req, trace)

    def verify_drop(self, trace):
        need("MAGS_MOVE_OFFLINE_FAILED" not in trace and self.snapshots == 1 and not self.moves
             and not self.plans and self.pending is None, "Unexpected drop operation")
        records = rows(trace)
        need([r["step"] for r in records] == ["ctrl-5", "select"] and all(
            r["active"] is True and r["dirty"] is False and r["focus"] == "pane" for r in records),
            "Drop started outside Project")
        marks = [line for line in trace.splitlines() if line.startswith("MAGS_FOLDER_DROP")]
        need(marks == ["MAGS_FOLDER_DROP draft Props/01 Amber.png", "MAGS_FOLDER_DROP cancelled"],
             "Missing or repeated drag or cancellation")
        expected = dict(initial(), **{"Assets/Props/Marker.png": png(50),
                                      "Assets/Props/Marker.png.meta": metadata("3" * 32)})
        base = self.root / "Assets"
        need(base.resolve(strict=True) == base and not base.is_symlink(), "Changed asset root")
        paths = list(base.rglob("*"))
        need(len(paths) == len(expected) + 1 and all(not p.is_symlink() for p in paths)
             and all((self.root / k).is_file() and (self.root / k).stat().st_nlink == 1
                     and (self.root / k).read_bytes() == v for k, v in expected.items()),
             "Drop changed the asset or importer")
        return dict(scope="native mouse, synthetic read-only bridge", steps=marks,
                    unchanged=len(expected), plans=0, moves=0)


def run(out, binary, drift=False, folder_drop=False, pivot_image=None, capture=None):
    need(not pivot_image or not (drift or folder_drop), "Select one replay")
    need(not (folder_drop and drift), "Folder drops cannot commit")
    need(capture is None or folder_drop, "Capture requires the folder drop replay")
    capture = capture.resolve(strict=True) if capture else None
    binary = binary.resolve(strict=True)
    out = out.resolve()
    out.mkdir()
    peer = PivotPeer(out, pivot_image) if pivot_image else (FolderPeer(out) if folder_drop else Peer(out, drift))
    bridge = peer.bridge
    prefs = str(peer.root / "Library/Preferences")
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=prefs, APPDATA=prefs, LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(peer.root), MAGS_CHECK_INPUT="asset-move-offline",
               MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1", MAGS_MOVE_NONCE=peer.nonce,
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    if pivot_image:
        env["MAGS_MOVE_PIVOT"] = "1"
    if folder_drop:
        env["MAGS_MOVE_DROP"] = "1"
    for key in ("DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "SYSTEMROOT"):
        if key in os.environ:
            env[key] = os.environ[key]

    def pulse():
        publish(bridge / "heartbeat.json", dict(**peer.identity, protocol=1, utcMs=time.time_ns() // 1000000))

    pulse()
    log = out / "input.log"
    preview = out / "move-draft.png"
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
                for path in (bridge / "inbox").glob("*.json"):
                    req = json.loads(path.read_text())
                    need(path.stem == req["id"], "Request ID mismatch")
                    result = peer.request(req, log.read_text())
                    path.unlink()
                    reply = dict(protocol=1, id=req["id"], ok=result is not None)
                    if result is None:
                        reply.update(error="That destination is occupied. Choose a different name.")
                    else:
                        reply.update(result=result)
                    publish(bridge / "outbox" / path.name, reply)
                if capture and not preview.exists() and "MAGS_FOLDER_DROP draft " in log.read_text():
                    subprocess.run([capture, str(proc.pid), preview], timeout=5,
                                   stdout=subprocess.DEVNULL, check=True)
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and not any((bridge / "inbox").glob("*.json")), "Exited with a pending request")
    if pivot_image:
        receipt = peer.verify_pivot(log.read_text())
        (out / "verified.json").write_text(json.dumps(receipt, indent=2))
        print("PASS native pivot preview, bottom-left coordinates and unchanged assets")
        return
    if folder_drop:
        receipt = peer.verify_drop(log.read_text())
        if capture:
            need(preview.is_file(), "Move draft capture missing")
            receipt["preview"] = preview.name
        (out / "verified.json").write_text(json.dumps(receipt, indent=2))
        print("PASS native folder drop and Escape, no request or write")
        return
    events = verify(peer, log.read_text())
    (out / "observations.json").write_text(json.dumps(dict(drift=drift, events=events, plans=peer.plans,
                                                             moves=peer.moves), indent=2))
    print("PASS GPUI synthetic Project Move · stale click, wrong focus, collision and one reviewed move · "
          + ("importer drift detected" if drift else "retained importer verified"))
