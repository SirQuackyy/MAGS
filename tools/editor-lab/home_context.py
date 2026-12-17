"""Native M10 input on a synthetic read-only peer, no provider or Unity.

Use a new output folder, a debug-assertions desktop binary and the closed,
disposable north117/Lab. Three hash-pinned fixture files are copied verbatim.
The copied import sidecar changes once after the Asset pin has been undone.
No scene files, installed Editor, credentials or user project list are used.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import time

from hierarchy_groups import publish
from review_inputs import need

EPOCH = "home-offline"
# The production Console acquires a project-specific worker lease before
# publishing. Use an intentionally invalid Editor version for this fake peer.
VERSION = b"m_EditorVersion: Home pin fixture\n"
SCENE = "Assets/Fixture.unity"
OBJECT = "GlobalObjectId_V1-2-0123456789abcdef0123456789abcdef-671-0"
GUID = "76c39d89a86a74f5096e3a6f7ecd97fa"
ASSET = "PierWalk.cs"
SIDECAR = ASSET + ".meta"
OTHER = "MagsInspectorProbeFields.cs.meta"
FILES = {
    ASSET: (1711, "3b020e6b239721bc3989669d8768488cd3024ffd84193baa74f12b6b184cf2a7"),
    SIDECAR: (59, "1566e33679f1e478948204698257601265ab79b26aeb242ce482d02e86b94c14"),
    OTHER: (59, "2addc6e4ae6ba23431ebc95fd152482638977b30f970888c1bc2c680b199644f"),
}
ENTRIES = [
    dict(level="Warning", message="PIN_PRIVATE_WARNING", stack="PIN_PRIVATE_STACK_1"),
    dict(level="Error", message="PIN_PRIVATE_ERROR", stack="PIN_PRIVATE_STACK_2"),
]
STEPS = ("seed wrong-focus scene duplicate undo-scene redo-scene no-asset choose asset undo-asset "
         "replace stale redo-asset no-log console log undo-log redo-log project projects return finish").split()
CLICKS = dict(scene="pin-draft-scene", duplicate="pin-draft-scene", choose="home-asset",
              asset="pin-draft-asset", stale="pin-draft-asset", console="console", log="pin-draft-check",
              project="project", projects="editor-home")
CLICKS.update({"no-asset": "pin-draft-asset", "no-log": "pin-draft-check", "return": "resume-scene"})


def same(a, b):
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def canonical(path):
    need(path.resolve(strict=True) == path, "Unexpected fixture link")
    return path


def checked(path, name):
    size, digest = FILES[name]
    need(canonical(path).is_file() and path.stat().st_size == size
         and hashlib.sha256(path.read_bytes()).hexdigest() == digest, "Wrong fixture asset identity")


def source_files(source):
    source = canonical(Path(os.path.abspath(source)))
    for name in [".mags-disposable", ".mags-inspector-probe"]:
        marker = canonical(source / name)
        need(marker.is_file() and marker.stat().st_size == 0, "Missing closed lab marker")
    need(canonical(source.parent / "closed.exit").read_bytes() in (b"0\n", b"0")
         and not os.path.lexists(source / "Temp/UnityLockfile"), "Source lab is still open")
    files = source / "Assets"
    for name in FILES:
        checked(files / name, name)
    return files


def expected():
    digest = hashlib.sha256()
    for entry in reversed(ENTRIES):
        raw = "{level}   {message}\n{stack}".format(**entry).encode()
        digest.update(len(raw).to_bytes(8, "little"))
        digest.update(raw)
    scene = dict(scene=SCENE, object=OBJECT, revision=21, tree=4)
    asset = dict(asset="Assets/" + ASSET, guid=GUID, importRevision=7)
    log = dict(consoleSample=2, errors=1, warnings=1, revision=digest.hexdigest())
    for i, step in enumerate(STEPS):
        pins = []
        if i >= 3 and i != 5:
            pins.append(scene)
        if i == 9 or i >= 13:
            pins.append(asset)
        if i == 16 or i >= 18:
            pins.append(log)
        yield dict(i=i, step=step, target=CLICKS.get(step), pins=pins,
                   section="Projects" if step == "return" else "", projects=0,
                   stale=i >= 11, refused=step in ("undo-scene", "choose", "redo-asset", "console"),
                   focus="pane" if i in (0, 8, 15, 19, 20, 21) else "prompt")


def rows(trace):
    return [json.loads(line[len("MAGS_HOME "):]) for line in trace.splitlines() if line.startswith("MAGS_HOME ")]


def require_prefix(trace, last):
    end = STEPS.index(last) + 1
    need(same(rows(trace), list(expected())[:end]), f"Unexpected input sequence before {last}")


class Peer:
    def __init__(self, out, source):
        files = source_files(source)
        self.source = source
        self.root = canonical(out) / "Home Pin Fixture"
        self.root.mkdir(mode=0o700)
        self.assets = self.root / "Assets"
        self.bridge = self.root / "Library/AgentBridge"
        self.identity = dict(pid=os.getpid(), unityVersion="Home pin fixture", projectPath=str(self.root))
        self.nonce = secrets.token_hex(16)
        self.seen = set()
        self.reads = []
        self.swapped = False
        for directory in (self.assets, self.bridge / "inbox", self.bridge / "outbox"):
            directory.mkdir(parents=True)
        (self.root / "ProjectSettings").mkdir()
        (self.root / "ProjectSettings/ProjectVersion.txt").write_bytes(VERSION)
        (self.root / ".mags-disposable").touch(exist_ok=False)
        (self.root / ".mags-home-fixture").write_text(self.nonce)
        for name in (ASSET, SIDECAR):
            shutil.copyfile(files / name, self.assets / name)
        self.isolated()

    def isolated(self):
        for path in (self.root, self.assets, self.bridge / "inbox", self.bridge / "outbox"):
            need(canonical(path).is_dir(), "Fixture not isolated")
        settings = canonical(self.root / "ProjectSettings")
        version = settings / "ProjectVersion.txt"
        need(not any(os.path.lexists(self.root / key) for key in (".git", "Packages"))
             and list(settings.iterdir()) == [version]
             and canonical(version).is_file() and version.stat().st_size == len(VERSION)
             and version.read_bytes() == VERSION
             and canonical(self.root / ".mags-disposable").stat().st_size == 0
             and canonical(self.root / ".mags-home-fixture").read_text() == self.nonce
             and {asset.name for asset in self.assets.iterdir()} == {ASSET, SIDECAR},
             "Unexpected project, marker or asset")
        checked(self.assets / ASSET, ASSET)
        checked(self.assets / SIDECAR, OTHER if self.swapped else SIDECAR)

    def advance(self, trace):
        if not self.swapped and '"replace"' in trace:
            self.isolated()
            require_prefix(trace, "replace")
            # Copy an existing importer identity verbatim, outside Assets,
            # then atomically replace only the synthetic lab's copied sidecar.
            src = source_files(self.source) / OTHER
            tmp = self.root / ".swap"
            with src.open("rb") as old, tmp.open("xb") as new:
                shutil.copyfileobj(old, new)
            checked(tmp, OTHER)
            tmp.replace(self.assets / SIDECAR)
            self.swapped = True
            self.isolated()

    def state(self, snapshot=False):
        obj = dict(id=OBJECT, name="Lantern", scene=SCENE, depth=0, prefab=False)
        result = dict(epoch=EPOCH, activeScene=SCENE, revision=21, treeRevision=4, assetRevision=7,
                      assetMoves=True, assetReceipt=2, dirty=False, playing=False, paused=False,
                      fixtureNonce=self.nonce, inspectorStamp="home",
                      selection=dict(**obj, parent="", position=[0, 0, 0], rotation=[0, 0, 0], scale=[1, 1, 1]))
        if snapshot:
            result.update(rows=[obj], limited=False)
        return result

    def request(self, req, trace):
        self.isolated()
        need(req["id"] not in self.seen and req["role"] == "studio" and same(req["protocol"], 1),
             "Repeated, wrong-role or incompatible request")
        self.seen.add(req["id"])
        cmd, args = req["command"], req["args"]
        if cmd == "ping":
            need(not self.reads and args == {}, "Unexpected reconnect")
            self.reads.append("ping")
            return dict(**self.identity, epoch=EPOCH, commands=["ping", "editor_objects", "console"])
        need(same(req["timeoutMs"], 6000), "Wrong read timeout")
        if cmd == "editor_objects" and same(args, dict(action="snapshot", editorEpoch=EPOCH)):
            need(self.reads == ["ping"], "Wrong snapshot order or replay")
            self.reads.append("snapshot")
            return self.state(snapshot=True)
        need(self.reads[:2] == ["ping", "snapshot"], "Read before snapshot")
        if cmd == "editor_objects" and same(args, dict(action="status", editorEpoch=EPOCH, componentOverview=True)):
            self.reads.append("status")
            return self.state()
        need(cmd == "console" and same(args, dict(limit=500, editorEpoch=EPOCH))
             and self.swapped and "console" not in self.reads, "Write, stale session or duplicate Console request")
        require_prefix(trace, "console")
        self.reads.append("console")
        return dict(entries=ENTRIES)


def verify(peer, trace):
    peer.isolated()
    source_files(peer.source)
    need(peer.swapped and [name for name in peer.reads if name != "status"] == ["ping", "snapshot", "console"]
         and "status" in peer.reads, "Missing proof of identity change or exact reads")
    need(not any(word in trace for word in ["PIN_PRIVATE_", "MAGS_HOME_FAILED", peer.nonce]),
         "Trace leaked message text or session identity, or desktop guard failed")
    observed = rows(trace)
    require_prefix(trace, "finish")
    events = [line for line in trace.splitlines() if line.startswith(("MAGS_HOME", "MAGS_RECEIPT "))]
    need(len(events) == len(STEPS) + 2 and events[-1] == "MAGS_HOME_DONE"
         and re.fullmatch(r'MAGS_RECEIPT "console" ok=true ms=\d+', events[STEPS.index("log")]),
         "Unexpected, missing, failed or out-of-order receipt")
    return observed


def run(out, source, binary, hold_ms):
    binary = binary.resolve(strict=True)
    need(binary.is_file() and 0 <= hold_ms <= 3500, "Expected debug binary and 0–3500 ms hold")
    source_files(source)
    out = out.resolve()
    out.mkdir(mode=0o700)
    peer = Peer(out, source)
    prefs = str(peer.root / "Library/Preferences")
    env = dict(PATH=os.defpath, HOME=str(out), LANG="en_US.UTF-8", APPDATA=prefs, LOCALAPPDATA=prefs,
               XDG_CONFIG_HOME=prefs, XDG_DATA_HOME=prefs, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(peer.root), MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="context-pins", MAGS_HOME_NONCE=peer.nonce, MAGS_HOME_PID=str(os.getpid()),
               MAGS_HOME_HOLD_MS=str(hold_ms))
    for key in ("DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "SYSTEMROOT"):
        if key in os.environ:
            env[key] = os.environ[key]

    def pulse():
        peer.isolated()
        publish(peer.bridge / "heartbeat.json", dict(**peer.identity, protocol=1, utcMs=time.time_ns() // 1_000_000))

    pulse()
    path = out / "input.log"
    with path.open("x") as output, subprocess.Popen([binary], cwd=out, env=env, stdout=output,
                                                   stderr=subprocess.STDOUT) as proc:
        try:
            start = last = time.monotonic()
            while proc.poll() is None:
                now = time.monotonic()
                need(now - start < 65, "Desktop input timed out")
                if now - last >= .25:
                    pulse()
                    last = now
                trace = path.read_text()
                peer.advance(trace)
                for file in (peer.bridge / "inbox").glob("*.json"):
                    need(canonical(file).is_file(), "Unexpected mailbox link")
                    request = json.loads(file.read_text())
                    need(file.stem == request["id"], "Request ID mismatch")
                    result = peer.request(request, path.read_text())
                    file.unlink()
                    publish(peer.bridge / "outbox" / file.name, dict(id=request["id"], protocol=1, ok=True, result=result))
                time.sleep(.01)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and not any((peer.bridge / "inbox").glob("*.json")), "Native failure or request pending")
    observed = verify(peer, path.read_text())
    with (out / "observations.json").open("x") as output:
        json.dump(dict(scope="native GPUI with a synthetic read-only peer", observations=observed,
                       reads=peer.reads, writes=[], sourceHashes={name: digest for name, (_, digest) in FILES.items()}),
                  output, indent=2)
    print("PASS native GPUI synthetic context · 22 observations · 12 clicks · 6 history keys · Projects → Scene")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=0, help="Hold after opening Projects and returning to Scene")
    args = parser.parse_args()
    run(args.out, args.source, args.binary, args.hold_ms)
