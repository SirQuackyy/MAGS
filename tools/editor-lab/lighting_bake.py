"""Native Lighting review replay. Synthetic mailbox reads only, with no Unity project."""
import argparse
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time
import uuid

COMMAND = "lighting_bake_reviewed"
VERSION = "MAGS OFFLINE BAKE"
NO_GI = "Mark a visible mesh Contribute GI in Unity and save the scene first."
OCCUPIED = "Existing lighting data or output folder. Review a replacement bake in Unity."
PLANS = [("Mixed", "Draft"), ("Mixed", "Draft"), ("Mixed", "Draft"),
         ("Baked", "Medium"), ("Baked", "High"), ("Mixed", "Draft")]
# Each observation precedes its click. None on the final row means no click.
STEPS = [
    ("legacy", 6, "Mixed", "Draft", None, "none"),
    ("upgrade", 6, "Mixed", "Draft", None, "legacy"),
    ("dismiss-block", 7, "Mixed", "Draft", 1, "none"),
    ("wrong-epoch", 6, "Mixed", "Draft", None, "none"),
    ("fully", 2, "Mixed", "Draft", None, "stale"),
    ("medium", 4, "Baked", "Draft", None, "none"),
    ("review", 6, "Baked", "Medium", None, "none"),
    ("change-quality", 5, "Baked", "Medium", 3, "none"),
    ("occupied", 6, "Baked", "High", None, "none"),
    ("realtime", 0, "Baked", "High", 4, "none"),
    ("mixed", 1, "Realtime", "High", None, "none"),
    ("draft", 3, "Mixed", "High", None, "none"),
    ("last", 6, "Mixed", "Draft", None, "none"),
    ("dismiss-ready", 7, "Mixed", "Draft", 5, "none"),
    ("finish", 6, "Mixed", "Draft", None, "none"),
]


def need(ok, why):
    if not ok:
        raise RuntimeError(why)


def plan(index):
    mode, quality = PLANS[index]
    res, size, direct, indirect = {"Draft": (10., 512, 16, 64), "Medium": (20., 1024, 32, 256),
                                   "High": (40., 2048, 64, 512)}[quality]
    return dict(mode=mode.lower(), bakedGI=True, mixedBakeMode="Shadowmask", lightBakeType=mode,
                lightmapResolution=res, lightmapMaxSize=size, directSampleCount=direct, indirectSampleCount=indirect)


def sample(index, epoch):
    ticket = f"{index + 1:032x}"
    return dict(scene="Assets/Offline Study.unity", epoch=("e" * 32 if epoch != "e" * 32 else "f" * 32)
                if index == 2 else epoch, ticket=ticket, guid="c" * 32, scope="d" * 32,
                dependency="a" * 32, file="b" * 64, plan=plan(index), giStatic=0 if index == 1 else 24,
                lightsChanged=2, copiesSettings=index == 3, settings=f"Assets/MAGS-{ticket}.lighting",
                output="Assets/Offline Study", blocker={1: NO_GI, 4: OCCUPIED}.get(index, ""))


def atomic(path, obj):
    tmp = path.with_suffix(".next")
    with tmp.open("x") as f:
        json.dump(obj, f, allow_nan=False)
    tmp.replace(path)


class Peer:
    """A strict protocol-1 read-only fixture. Never relay any request to another inbox."""
    def __init__(self, root, epoch):
        self.root = root
        self.epoch = epoch
        self.ids = set()
        self.next = 0
        self.awaiting = False
        self.calls = []

    def reply(self, request):
        name, args, ident = request["command"], request["args"], request["id"]
        need(request["protocol"] == 1 and request["role"] == "studio" and str(uuid.UUID(ident)) == ident
             and ident not in self.ids and self.next < len(PLANS), "Wrong role, duplicate or extra request")
        self.ids.add(ident)
        if not self.awaiting:
            need(name == "ping" and args == {} and request["timeoutMs"] == 4000, "Unexpected ping or attempted edit")
            enabled = self.next != 0
            self.awaiting = enabled
            result = dict(projectPath=str(self.root), pid=os.getpid(), unityVersion=VERSION, epoch=self.epoch,
                          commands=["lighting_bake_status", COMMAND] if enabled else ["lighting_bake"])
            if not enabled:
                self.next += 1
        else:
            expected = dict(op="review", plan=plan(self.next), editorEpoch=self.epoch)
            need(name == COMMAND and request["timeoutMs"] == 30000 and args == expected
                 and args["plan"]["bakedGI"] is True, "Unexpected bake, write, replay, or wrong preset")
            result = sample(self.next, self.epoch)
            self.awaiting = False
            self.next += 1
        self.calls.append(name)
        return dict(protocol=1, id=ident, ok=True, result=result, durationMs=1)

    def complete(self):
        need(self.calls == ["ping"] + ["ping", COMMAND] * 5 and not self.awaiting and self.next == 6,
             "Missing read or wrong number of mailbox requests")


def verify(text, epoch, pid):
    need("MAGS_QA_FORBIDDEN" not in text and "MAGS_BAKE_ABORT" not in text, "Driver refused this fixture")
    lines = [s for s in text.splitlines() if s.startswith("MAGS_BAKE_")]
    need(len(lines) == len(STEPS) + 2 and lines[-1] == "MAGS_BAKE_DONE"
         and lines[8] == f"MAGS_BAKE_PREVIEW {pid}", "Missing or duplicate completion or preview")
    states = [json.loads(s.removeprefix("MAGS_BAKE_OBSERVE "))
              for s in lines if s.startswith("MAGS_BAKE_OBSERVE ")]
    need(len(states) == len(STEPS), "Missing control receipts")
    for state, (step, slot, mode, quality, review, notice) in zip(states, STEPS):
        expected = sample(review, epoch) if review is not None else None
        ready = expected is not None and expected["blocker"] == ""
        need([state[k] for k in ("step", "slot", "mode", "quality", "notice")]
             == [step, slot, mode, quality, notice] and state["review"] == expected
             and state["offline"] is True and state["confirm"] is ready and state["ready"] is ready
             and state["dismiss"] is (review is not None) and state["reviewButton"] is (mode != "Realtime"),
             f"Unexpected controls, receipt or action at {step}")
        left, top, right, bottom = state["mask"]
        x, y = state["x"], state["y"]
        need(all(type(f) in (int, float) and math.isfinite(f) and 0 <= f < 32768
                 for f in (left, top, right, bottom, x, y)) and left + 3 < x < right - 3 and top + 3 < y < bottom - 3,
             f"Clipped or unmeasured control at {step}")
    return {"fixture": "offline GPUI / synthetic mailbox", "observations": len(states), "clicks": len(states) - 1,
            "reviewReads": 5, "editorWrites": 0, "saves": 0, "bakeStarted": False, "desktopPid": pid}


def run(binary, out, preview_seconds, *, relay=None):
    need(sys.platform == "darwin" and 0 <= preview_seconds <= 15, "Use a local Mac and bounded preview")
    binary = binary.resolve(strict=True)
    with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(all(image.find(s) >= 0 for s in (b"MAGS_BAKE_DONE", b"MAGS_BAKE_OBSERVE",
                                               b"MAGS_BAKE_PREVIEW", b"MAGS_BAKE_NONCE")),
             "Use the debug build with the offline bake driver")
        if relay is not None:
            need(all(image.find(s) >= 0 for s in (b"MAGS_BAKE_READ_RELAY", b"MAGS READ RELAY",
                                                  b"live-mixed", b"live-review")),
                 "The binary lacks the read-only relay driver")
        sha = hashlib.sha256(image).hexdigest()
    out = out.absolute()
    need(not os.path.lexists(out) and out.resolve() == out and out.parent.is_dir(), "Use a new local output folder")
    for ancestor in out.parents:
        need(not any(os.path.lexists(ancestor / p) for p in ("ProjectSettings", "Assets", ".mags-disposable")),
             "Keep this fixture outside all project folders")
    out.mkdir(mode=0o700)
    root = out / "Lab"
    mb = root / "Library/AgentBridge"
    inbox, outbox = mb / "inbox", mb / "outbox"
    inbox.mkdir(parents=True)
    outbox.mkdir()
    (root / ".mags-disposable").touch(exist_ok=False)
    nonce, epoch = secrets.token_hex(16), secrets.token_hex(16)
    (root / ".mags-bake-read").write_text(nonce)
    peer = Peer(root, epoch) if relay is None else relay
    version = VERSION
    if relay is not None:
        version = "MAGS READ RELAY"
        epoch = peer.bind(root, nonce, sha)
        with (root / ".mags-bake-relay").open("x") as f:
            f.write(nonce)

    def pulse():
        atomic(mb / "heartbeat.json", dict(protocol=1, pid=os.getpid(), projectPath=str(root),
               fixture=nonce, unityVersion=version, utcMs=time.time_ns() // 1_000_000,
               isCompiling=False, isPlaying=False, isUpdating=False, busyJobId=None))

    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(out),
               XDG_CONFIG_HOME=str(out / "prefs"), XDG_DATA_HOME=str(out / "data"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_EDITOR_START="lighting",
               MAGS_CHECK_INPUT="lighting-bake", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_BAKE_PEER=str(os.getpid()), MAGS_BAKE_HOLD=str(preview_seconds), MAGS_BAKE_NONCE=nonce)
    if relay is not None:
        env["MAGS_BAKE_READ_RELAY"] = "1"
    log = out / "input.log"
    pulse()
    with log.open("x") as file, subprocess.Popen([binary], env=env, cwd=out, stdout=file,
                                                  stderr=subprocess.STDOUT) as child:
        try:
            (out / "desktop.pid").write_text(str(child.pid))
            end = time.monotonic() + 82 + preview_seconds
            next_pulse = 0
            preview = False
            while child.poll() is None:
                now = time.monotonic()
                need(now < end and log.stat().st_size < 2_000_000, "Timed out or excessive log")
                if now >= next_pulse:
                    pulse()
                    next_pulse = now + .44
                for path in inbox.glob("*.json"):
                    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_size <= 4096,
                         "Invalid mailbox entry")
                    request = json.loads(path.read_text())
                    need(path.stem == request["id"], "Request ID mismatch")
                    response = peer.reply(request)
                    # A real attached read can take longer than an offline
                    # pulse. Renew only the staging heartbeat after it returns.
                    if relay is not None:
                        pulse()
                    path.unlink()
                    atomic(outbox / path.name, response)
                if not preview and f"MAGS_BAKE_PREVIEW {child.pid}" in log.read_text(errors="replace").splitlines():
                    if relay is not None:
                        peer.current()
                        pulse()
                    preview = True
                    atomic(out / "preview.ready", {"pid": child.pid, "hold": preview_seconds})
                    print("MAGS_BAKE_PREVIEW", child.pid, flush=True)
                time.sleep(.025)
            need(child.wait() == 0, "Unexpected desktop exit")
        finally:
            if child.poll() is None:
                child.kill()
    peer.complete()
    need(not list(inbox.iterdir()) and not list(outbox.iterdir())
         and not any(os.path.lexists(root / name) for name in ("Assets", "Packages", "ProjectSettings", "Design", ".git"))
         and (root / ".mags-bake-read").read_text() == nonce
         and (root / ".gamedev-studio/studio.db").is_file(), "Unexpected write, unconsumed request or missing Studio")
    text = log.read_text(errors="strict")
    result = verify(text, epoch, child.pid) if relay is None else relay.verify(text, child.pid)
    result.update(binary=sha, commands=peer.calls)
    atomic(out / "verified.json", result)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--preview-seconds", type=int, choices=range(16), default=0)
    print(json.dumps(run(**vars(parser.parse_args()))))
