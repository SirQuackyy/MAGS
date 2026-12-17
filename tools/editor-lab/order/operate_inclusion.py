"""Audit first, then optionally run one owned, fresh, disposable Unity inclusion proof."""
import argparse
from contextlib import redirect_stdout
import hashlib
from io import StringIO
import json
import os
from pathlib import Path
import re
import secrets
import subprocess as sp
import sys
import time

from attached_inclusion import (CHECK, CHANGE, STATUS, UNITY, SETTINGS, GUID, executable, heartbeat,
                                issued, owner, profile, run_inclusion, scene_inventory, exact_json)
from inclusion_audit import HIERARCHY, audit, console, load, snapshot
from prepare_inclusion import (CURRENT, HERE, PACKAGE, PREPARER, SOURCE, absent, digest, exact,
                               hashes, need, package, prepare, read, sha, source_files)

sys.path.insert(0, str(HERE.parent))
from probe import call

BINARY = "0befd8a598b51a3ffa4c8cdc3162e6477c6c73c658b4e4a1c924632ffbb4de82"
MANAGED = "Assets/Editor/MagsOrderManaged.cs"
MARK = ".mags-order-run"
STOP = "MagsOrderClose"
REPO = HERE.parents[2]


def store(path, data):
    exact(path.parent, True)
    with path.open("xb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())


def save(path, value):
    store(path, (json.dumps(value, sort_keys=True, indent=2)+"\n").encode())


def check_pin(pin):
    need(__debug__ and re.fullmatch("[0-9a-f]{40}", pin), "Normal Python and a full frozen source pin required")
    def git(*args):
        return sp.check_output(["/usr/bin/git", "--no-optional-locks", "-C", REPO, *args], text=True).strip()
    need(git("rev-parse", "HEAD") == pin and
         not git("status", "--porcelain", "--untracked-files=all", "--", HERE, HERE.parent/"probe.py", CURRENT),
         "Expected the exact committed verifier and package")


def seed(source):
    files = hashes(source_files(source))
    need(absent(source/"Library/AgentBridge/heartbeat.json")
         and sha(read(source.parent/"final-scene.json")) == "e81925c0595c88539f6d9fc7db4c69a6e2d04089856035ae090202eb15f675f3"
         and digest(load(source.parent/"final-scene.json")["rows"]) == HIERARCHY, "Untrusted or active seed")
    # flight99's retired Library can contain unclaimed responses. Never open, copy or drain it.
    return files


def signed():
    exact(UNITY)
    with UNITY.open("rb") as stream:
        need(hashlib.file_digest(stream, "sha256").hexdigest() == BINARY and os.access(UNITY, os.X_OK),
             "Wrong Editor binary")
    need("arm64" in sp.check_output(["/usr/bin/file", UNITY], text=True), "Expected the arm64 Editor")
    sp.run(["/usr/bin/codesign", "--verify", "--strict", UNITY], check=True, timeout=90)


def destination(source, out):
    exact(out.parent, True)
    token = out.with_name("."+out.name+".issued")
    need(out.parent == source.parents[2]/"pass100" and re.fullmatch(r"north-inclusion-[a-z0-9-]{1,48}", out.name)
         and absent(out) and absent(token), "Fresh dedicated pass100 name required. No reissues.")
    return token


def mailbox(root, closed=False):
    box = root/"Library/AgentBridge"
    exact(box, True)
    for p in box.iterdir():
        if p.name in ("heartbeat.json.tmp", "console.jsonl.tmp") and not closed:
            # Unity publishes telemetry by atomic rename. These files are never commands.
            need(not p.is_symlink(), "Linked telemetry")
            continue
        if p.name in ("heartbeat.json", "console.jsonl"):
            exact(p)
            need(not closed or p.name != "heartbeat.json", "Heartbeat remains after exit")
        else:
            need(p.name in ("eval", "inbox", "outbox", "requests", "jobs", "shots", "studio-receipts"),
                 "Unrecognized mailbox entry")
            exact(p, True)
            need(not any(p.iterdir()), "Pending commands or unclaimed replies")
    for name in ("inbox", "outbox", "requests", "jobs"):
        exact(box/name, True)
    if closed:
        need(absent(root/"Temp/UnityLockfile"), "Editor lock remains")
    else:
        exact(box/"heartbeat.json")
    for name in ("check-scene-menu", "fixture-asset-check", "scene-menu-result"):
        need(absent(root/"Library"/name), "Unrelated pending action")
    expected = {STOP+".verified"} if closed else set()
    need({p.name for p in (root/"Library").glob(STOP+"*")} == expected, "Unresolved closure state")


def project(root, original, bridge, nonce):
    need(read(root/MARK) == nonce.encode() and read(root/MANAGED) == read(HERE/"MagsOrderManaged.cs")
         and read(root/PREPARER) == read(HERE/"MagsOrderLab.cs")
         and digest(hashes(package(root/PACKAGE))) == bridge, "Changed observer or package")
    for name, expected in original.items():
        if name != SETTINGS:
            need(sha(read(root/name)) == expected, "Changed original input")
    # Permit only the two setup scripts, one copied scene and Unity metadata.
    extra = {PREPARER, MANAGED, "Assets/MagsDisabled.unity"}
    extra.update({n+".meta" for n in extra})
    for p in (root/"Assets").rglob("*"):
        need(not p.is_symlink() and (p.is_dir() or p.relative_to(root).as_posix() in (original.keys() | extra)),
             "Unreviewed asset or script in managed lab")


def idle(root, child, nonce):
    until = time.monotonic()+480
    stamps = []
    ready, beat = root/"Library/MagsOrderReady", root/"Library/AgentBridge/heartbeat.json"
    while time.monotonic() < until:
        need(child.poll() is None, "Editor exited before setup")
        time.sleep(.5)
        if absent(ready) or absent(beat):
            continue
        need(read(ready, 32) == str(child.pid).encode() and read(root/MARK) == nonce.encode(),
             "Unexpected fixture owner")
        value = load(beat)
        owner(value, root, child.pid)
        now, stamp = time.time_ns()//1_000_000, value["utcMs"]
        need(type(stamp) is int and stamp <= now+500 and (not stamps or stamp >= stamps[-1]),
             "Clock or process changed")
        if value["isCompiling"] or value["isUpdating"] or value["busyJobId"] is not None or now-stamp >= 2500:
            stamps = []
            continue
        heartbeat(value, root, child.pid, now)
        if stamps and stamp-stamps[-1] >= 2500:
            stamps = []
        if not stamps or stamp > stamps[-1]:
            stamps.append(stamp)
        if stamps[-1]-stamps[0] >= 20000:
            return stamps
    raise TimeoutError("No sustained idle heartbeat in this issued lab")


class Session:
    def __init__(self, root, child, bridge, original, nonce):
        self.root, self.child, self.bridge = root, child, bridge
        self.original, self.nonce = original, nonce
        self.epoch = self.initial = None
        self.events = []
        self.diagnostics_by_phase = {}

    def current(self):
        root, child = self.root, self.child
        need(child.poll() is None and read(root/MARK) == self.nonce.encode(), "Owner lost")
        executable(child.pid)
        issued(root, child.pid, self.bridge)
        mailbox(root)
        heartbeat(load(root/"Library/AgentBridge/heartbeat.json"), root, child.pid, time.time_ns()//1_000_000)

    def send(self, root, cmd, args):
        need(root == self.root and cmd in ("ping", STATUS, "console", CHECK, CHANGE),
             "Unsupported operation or target")
        if cmd not in ("ping", "console"):
            need(self.epoch and args["editorEpoch"] == self.epoch, "Foreign Editor epoch")
        if cmd == CHANGE:
            need(args.get("op") == "setEnabled" and args.get("target") == "macos"
                 and type(args.get("slot")) is int and args["slot"] == 1 and type(args.get("enabled")) is bool
                 and set(args) == {"op", "target", "editorEpoch", "slot", "enabled", "stamp", "guid"},
                 "Unexpected operation in a disposable inclusion run")
            project(root, self.original, self.bridge, self.nonce)
        elif cmd == STATUS:
            need(args.get("action") in ("snapshot", "status") and set(args) == {"action", "editorEpoch"},
                 "Unexpected object action in the read-only probe")
        self.current()
        trace = StringIO()
        try:
            with redirect_stdout(trace):
                result = call(root, cmd, args)
        finally:
            if trace.getvalue():
                event = json.loads(trace.getvalue())
                event["requestSha256"] = digest(args)
                save(root.parent/"wire"/f"{len(self.events):02d}.json", event)
                self.events.append(event)
        if cmd == "ping":
            owner(result, root, self.child.pid)
            need(GUID.fullmatch(result["epoch"]) and self.epoch in (None, result["epoch"]), "Domain reload")
            self.epoch = result["epoch"]
        if cmd == STATUS and self.initial:
            need(result["epoch"] == self.epoch and result["sceneSet"] == self.initial["sceneSet"]
                 and result["activeScene"] == "Assets/North Pier.unity" and result["dirty"] is False
                 and result["playing"] is False, "Scene ownership changed")
        return result

    def diagnostics(self, phase):
        entries = self.send(self.root, "console", dict(minLevel="warning", limit=2000))["entries"]
        result = console(entries)
        save(self.root.parent/("console-"+phase+".json"), result)
        self.diagnostics_by_phase[phase] = result
        print("Console", phase, result, flush=True)
        need(not result["errors"] and not result["otherWarnings"], "Unexpected Console messages")

    def check_profile(self):
        guids, _ = scene_inventory(self.root)
        data = self.send(self.root, CHECK, dict(editorEpoch=self.epoch, target="macos"))
        exact_json(data, profile(self.epoch, guids, False), "Expected the original pristine shared list")

    def verify(self):
        root, folder = self.root, self.root.parent
        project(root, self.original, self.bridge, self.nonce)
        self.send(root, "ping", {})
        query = dict(editorEpoch=self.epoch, action="snapshot")
        self.initial = snapshot(self.send(root, STATUS, query), self.epoch)
        save(folder/"initial.json", self.initial)
        self.diagnostics("startup")
        self.check_profile()
        print("Verified the 47 original hierarchy rows. Starting one inclusion proof.", flush=True)
        run_inclusion(root, self.child.pid, self.send)
        self.diagnostics("closing")
        self.send(root, "ping", {})
        self.check_profile()
        final = snapshot(self.send(root, STATUS, query), self.epoch)
        exact_json(final, self.initial, "Scene changed before close")
        self.send(root, STATUS, dict(query, action="status"))
        save(folder/"final.json", final)
        return self.evidence()

    def evidence(self):
        folder = self.root.parent
        wire = sorted((folder/"wire").iterdir())
        need([p.name for p in wire] == [f"{i:02d}.json" for i in range(len(self.events))],
             "Wire records absent or contaminated")
        exact_json([load(p) for p in wire], self.events, "Wire proof changed")
        for name in ("initial.json", "final.json"):
            exact_json(load(folder/name), self.initial, "Snapshot changed")
        for phase in ("startup", "closing"):
            exact_json(load(folder/("console-"+phase+".json")), self.diagnostics_by_phase[phase],
                       "Console report changed")
        project(self.root, self.original, self.bridge, self.nonce)
        return dict(audit(folder, self.child.pid, self.bridge, self.initial, self.events),
                    console=self.diagnostics_by_phase)

    def close(self, report):
        root, child = self.root, self.child
        folder = root.parent
        command = "|".join((self.nonce, str(child.pid), self.epoch, self.initial["sceneSet"],
                            report["settingsSha256"])).encode()
        exact_json(self.evidence(), report, "Evidence changed before closure")
        self.current()
        store(root/"Library"/(STOP+".tmp"), command)
        # Publish without replacing an existing close request. There is never a second attempt.
        os.link(root/"Library"/(STOP+".tmp"), root/"Library"/STOP)
        (root/"Library"/(STOP+".tmp")).unlink()
        print("One clean shutdown request issued. Waiting for the owned Editor.", flush=True)
        until = time.monotonic()+480
        while child.poll() is None:
            need(absent(root/"Library"/(STOP+".refused")), "Unity refused to close after a state change")
            if time.monotonic() >= until:
                raise TimeoutError("Shutdown unconfirmed. No second request or process signal.")
            time.sleep(.5)
        need(child.returncode == 0 and read(root/"Library"/(STOP+".verified")) == command,
             "Unverified shutdown")
        mailbox(root, closed=True)
        exact_json(self.evidence(), report, "Evidence or project changed on shutdown")


def run(source, out, pin, launch):
    token = destination(source, out)
    check_pin(pin)
    original = seed(source)
    plan = prepare(source)
    signed()
    claim = dict(pin=pin, editorSha256=BINARY, bridge=plan["bridge"], seed=SOURCE, rowsSha256=HIERARCHY,
                 managed=sha(read(HERE/"MagsOrderManaged.cs")), operator=sha(read(Path(__file__).resolve())))
    print("Signed Editor and closed source verified", json.dumps(claim), flush=True)
    if not launch:
        return
    nonce = secrets.token_hex(16)
    save(token, dict(claim, nonceSha256=sha(nonce.encode())))
    exact_json(prepare(source, out), dict(plan, prepared=True), "Source changed after audit")
    root = out/"Lab"
    store(root/MANAGED, read(HERE/"MagsOrderManaged.cs"))
    store(root/MARK, nonce.encode())
    (out/"wire").mkdir(mode=0o700)
    project(root, original, plan["bridge"], nonce)
    need(absent(root/"Library") and absent(root/"Temp") and absent(root/".git") and
         sha(read(root/SETTINGS)) == original[SETTINGS], "Existing project state")
    check_pin(pin)
    env = {k: os.environ[k] for k in ("HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG",
                                      "__CF_USER_TEXT_ENCODING") if k in os.environ}
    env["PATH"] = "/usr/bin:/bin:/usr/sbin:/sbin"
    cmd = [UNITY, "-projectPath", root, "-logFile", out/"attached.log",
           "-executeMethod", "MagsOrderManaged.Prepare", "-magsOrderRun", nonce]
    with (out/"launcher.log").open("xb") as log:
        child = sp.Popen(cmd, cwd=out, stdin=sp.DEVNULL, stdout=log, stderr=sp.STDOUT,
                         start_new_session=True, env=env)
    store(out/"attached.pid", str(child.pid).encode())
    print("Waiting for fresh idle Editor", child.pid, flush=True)
    stamps = idle(root, child, nonce)
    save(out/"idle.json", dict(pid=child.pid, stamps=stamps))
    lab = Session(root, child, plan["bridge"], original, nonce)
    report = lab.verify()
    check_pin(pin)
    exact_json(seed(source), original, "Seed changed before closure")
    save(out/"closing.json", report)
    lab.close(report)
    check_pin(pin)
    exact_json(seed(source), original, "Seed changed after closure")
    exact_json(load(token), dict(claim, nonceSha256=sha(nonce.encode())), "Issuance changed")
    exact_json(load(out/"closing.json"), report, "Closing record changed")
    store(out/"closed.exit", b"0\n")
    save(out/"verified.json", dict(report, **claim, closed=True, emptyMailbox=True, seedUnchanged=True))
    print("PASS managed inclusion proof, matching close receipt, unchanged seed and no pending work.", flush=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("source", type=Path)
    ap.add_argument("--output", type=Path, required=True)
    ap.add_argument("--commit", required=True)
    ap.add_argument("--launch", action="store_true")
    ap.add_argument("--write", action="store_true")
    args = ap.parse_args()
    if args.launch != args.write:
        ap.error("An attached run requires both --launch and --write. Omit both for a read-only audit.")
    os.umask(0o077)
    run(args.source, args.output, args.commit, args.launch)
