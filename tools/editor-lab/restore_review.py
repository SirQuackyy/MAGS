"""Exercise read-only Restore Points in two new offline Studios on macOS.

Each project has a synthetic held workflow and one real linked Git checkout.
A separate process fingerprints each checkout before allowing the first review.
The driver clicks Review, optional file filters and Cancel. It never confirms a restore.
"""
import argparse
from contextlib import closing
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import time

from thread_switch import PROJECTS, MARKERS, TABLES, exact, file, fixture, need
from workspace_pending import capture

IDEA = "idea-0001-beacon"
BRANCH = f"studio/{IDEA}/unity-systems"
TASK = f"unity-systems-{IDEA}"
SAVED = f"refs/checkpoints/{IDEA}.light/1"


def environment(home, hold_ms):
    return dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(home),
                XDG_CONFIG_HOME=str(home / "prefs"), XDG_DATA_HOME=str(home / "data"),
                GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
                GIT_CEILING_DIRECTORIES=str(home), GIT_TERMINAL_PROMPT="0", GIT_OPTIONAL_LOCKS="0",
                GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
                GIT_AUTHOR_NAME="Review", GIT_COMMITTER_NAME="Review",
                GIT_AUTHOR_EMAIL="review@example.invalid", GIT_COMMITTER_EMAIL="review@example.invalid",
                MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(home / "ThreadLab"), MAGS_CHECK_INPUT="thread-switch",
                MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1", MAGS_THREAD_HOLD_MS=str(hold_ms),
                MAGS_THREAD_EVENTS="1", MAGS_THREAD_RESTORE="1")


def inventory(root, project, env):
    work = root / "worktrees" / TASK
    need(project in PROJECTS and root.parent.name == project and root.name == "Pier"
         and all(p.resolve(strict=True) == p and p.is_dir() for p in [root, work, root / ".git"])
         and all(file(root / m).stat().st_size == 0 for m in MARKERS)
         and not any((root / "Assets").iterdir()) and not (root / "ProjectSettings").exists()
         and not (root / "Library/AgentBridge/heartbeat.json").exists(), "Unexpected lab or live Editor")
    db = file(root / ".gamedev-studio/studio.db")
    with closing(sqlite3.connect(db.as_uri() + "?mode=ro", uri=True)) as conn:
        conn.execute("PRAGMA query_only=ON")
        conn.execute("PRAGMA trusted_schema=OFF")
        rows = conn.execute("SELECT id,idea_id,task_id,step,worktree,ref_name,commit_oid,"
                            "thread_id,next_turn_id FROM checkpoints").fetchall()
        need(len(rows) == 1 and rows[0][:6] == (1, IDEA, "light", 1, str(work), SAVED)
             and rows[0][7:] == (None, None), "Wrong saved checkpoint")
        need(conn.execute("SELECT id,gate FROM ideas").fetchall() == [(IDEA, "approved")]
             and conn.execute("SELECT task_id,status,attempts FROM tasks ORDER BY task_id").fetchall()
             == [("light", "done", 1), ("qa", "done", 1)]
             and conn.execute("SELECT value FROM meta WHERE key=?", ("mags-pause:" + IDEA,)).fetchall()
             == [("fixture",)], "Task execution, approvals or holds changed")
        need(all(conn.execute("SELECT COUNT(*) FROM " + t).fetchone() == (0,) for t in TABLES
                 if t not in ("ideas", "tasks")), "Unexpected agent, turn or usage")
        state = {k: conn.execute("SELECT * FROM " + k + " ORDER BY rowid").fetchall()
                 for k in ("ideas", "tasks", "checkpoints")}

    def git(path, *args):
        return subprocess.run(["git", "--no-optional-locks", *args], cwd=path, env=env, check=True,
                              stdout=subprocess.PIPE, timeout=5).stdout

    def rev(path, key):
        oid = git(path, "rev-parse", "--verify", key).decode().strip()
        need(re.fullmatch("[a-f0-9]{40}", oid), "Missing object identity")
        return oid

    before = f"{project} current\n".encode()
    after = f"{project} saved\n".encode()
    head = rev(work, "HEAD")
    snapshot = rev(work, SAVED)
    parent = rev(work, SAVED + "^")
    need(rows[0][6] == snapshot and len({head, snapshot, parent}) == 3
         and rev(root, "HEAD") == parent and rev(work, "HEAD^") == parent
         and git(work, "symbolic-ref", "--short", "HEAD").decode().strip() == BRANCH
         and not git(root, "for-each-ref", "refs/mags/restore", "refs/mags/restore-pending"),
         "Unexpected restore, branch or snapshot")
    need(file(work / "Beacon.txt").read_bytes() == git(work, "cat-file", "blob", "HEAD:Beacon.txt") == before
         and git(work, "cat-file", "blob", SAVED + ":Beacon.txt") == after
         and file(work / "keep.cache").read_bytes() == b"Private ignored bytes\n"
         and file(work / "draft.txt").read_bytes() == b"Private unsaved draft\n"
         and file(root / "Beacon.txt").read_bytes() == b"Project baseline\n", "Changed working file")
    inbox = root / "Library/AgentBridge/chat/inbox"
    need(not inbox.exists() or not any(inbox.iterdir()), "Unexpected agent request")
    evidence = dict(idea=IDEA, id=1, step=1, task="light", reset=["light", "qa"], branch=BRANCH,
                    head=head, parent=parent, snapshot=snapshot, before=rev(work, "HEAD:Beacon.txt"),
                    after=rev(work, SAVED + ":Beacon.txt"), bytes=len(after), revertsThread=False,
                    priorBytes=len(before), impact=f"{len(before)} → {len(after)} B · First change at line 1",
                    staleOwnerRefused=project == "Beta", cancelVisible=True)
    if env.get("MAGS_RESTORE_FILTER") == "1":
        name = "Z-Removed.txt"
        need(file(work / name).read_bytes() == git(work, "cat-file", "blob", "HEAD:" + name)
             == f"{project} newer file\n".encode() and not git(work, "ls-tree", SAVED, "--", name),
             "Removed file absent, modified or already present in checkpoint")
        evidence["removal"] = rev(work, "HEAD:" + name)
    return evidence, capture(root / ".git"), capture(work), state


def verify(text, records, file_filter=False):
    need(all(s not in text for s in ("MAGS_THREAD_FAILED", "MAGS_RECEIPT", "MAGS_RESTORE_BLOCKED",
         "MAGS_THREAD_BLOCKED", "MAGS_CHECK_FAILED", "panicked at", "Beacon.txt", "Z-Removed.txt", "newer file", "Private ignored bytes",
         "Private unsaved draft", "Alpha current", "Beta current", "Alpha saved", "Beta saved")),
         "Failure, dispatch or file content in trace")
    expected = []
    for p in PROJECTS:
        need(("removal" in records[p]) == file_filter, "Unexpected file filter evidence")
        expected.append("MAGS_RESTORE_READY " + p)
        for phase in (["review", "held"] if p == "Alpha" else ["review"]):
            expected.extend(["MAGS_PROJECTS click restore-review",
                             dict(project=p, phase=phase, review=records[p])])
            if phase == "review":
                if file_filter:
                    for name in ("restore-removed", "restore-all"):
                        expected.extend(["MAGS_PROJECTS click " + name, f"MAGS_RESTORE_FILTER {p} {name}"])
                expected.extend(["MAGS_PROJECTS click restore-cancel", "MAGS_RESTORE_CANCEL " + p])
    expected.extend(["MAGS_RESTORE_DONE", "MAGS_THREAD_DONE"])
    rows = [json.loads(s.removeprefix("MAGS_RESTORE ")) if s.startswith("MAGS_RESTORE ") else s
            for s in text.splitlines() if s.startswith(("MAGS_RESTORE", "MAGS_PROJECTS", "MAGS_THREAD"))]
    need(exact(expected, rows), "Incorrect review, owner refusal, navigation or cancellation")
    a, b = (records[p] for p in PROJECTS)
    need(a["id"] == b["id"] == 1 and a["snapshot"] != b["snapshot"]
         and a["head"] != b["head"] and a["before"] != b["before"] and a["after"] != b["after"],
         "Expected independently distinguishable projects")
    if file_filter:
        need(a["removal"] != b["removal"] and all(re.fullmatch("[a-f0-9]{40}", r["removal"]) for r in (a, b)),
             "Removal evidence must be project-specific")
    return dict(projects=2, inputClicks=9 if file_filter else 5, reviews=3, cancellations=2, equalCheckpointId=1,
                staleOwnerRefused=True, restored=0, agentRequests=0, gitUnchanged=True,
                source="Synthetic held workflows in disposable local Studios with real Git worktrees")


def run(binary, out, hold_ms, file_filter=False):
    need(sys.platform == "darwin" and 0 <= hold_ms <= 3500, "Use a macOS development binary and 0–3500 ms hold")
    binary = binary.resolve(strict=True)
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(data[:4] in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf")
             and all(data.find(token) >= 0 for token in (
                 b"MAGS_THREAD_RESTORE", b"MAGS_RESTORE_BLOCKED", b"MAGS_RESTORE_READY", b"MAGS_RESTORE_DONE")),
             "Build lacks the protected Restore replay")
        if file_filter:
            need(data.find(b"MAGS_RESTORE_FILTER") >= 0, "Build lacks the file filter replay")
        executable = hashlib.sha256(data).hexdigest()
    out = out.resolve()
    roots, _ = fixture(out)
    env = environment(out, hold_ms)
    if file_filter:
        env["MAGS_RESTORE_FILTER"] = "1"
    log = out / "input.log"
    frozen = {}
    with log.open("x") as stream:
        with subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT) as app:
            try:
                deadline = time.monotonic() + 85
                while app.poll() is None:
                    need(time.monotonic() < deadline, "Restore review timeout")
                    lines = log.read_text().splitlines()
                    for root, project in zip(roots[1:], PROJECTS):
                        if project not in frozen and f"MAGS_RESTORE_READY {project}" in lines:
                            need(lines.count(f"MAGS_RESTORE_READY {project}") == 1,
                                 "Repeated fixture setup")
                            frozen[project] = inventory(root, project, env)
                            (out / f"{project}.observed").touch(mode=0o600, exist_ok=False)
                    time.sleep(.04)
                need(app.returncode == 0 and list(frozen) == list(PROJECTS), "Incomplete desktop session")
            finally:
                if app.poll() is None:
                    app.terminate()
                    app.wait(timeout=10)
    for root, project in zip(roots[1:], PROJECTS):
        need(inventory(root, project, env) == frozen[project], "Review modified Git, files or workflow records")
    result = verify(log.read_text(), {k: v[0] for k, v in frozen.items()}, file_filter)
    result["binarySHA256"] = executable
    with (out / "verified.json").open("x") as output:
        json.dump(result, output, indent=2)
    print("PASS", json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--hold-ms", type=int, default=0)
    parser.add_argument("--file-filter", action="store_true", help="Review only removals, then return to all files")
    args = parser.parse_args()
    run(args.binary, args.out, args.hold_ms, args.file_filter)
