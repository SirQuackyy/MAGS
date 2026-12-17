"""Exercise the Git save point palette and Workspace in a new offline GPUI lab."""
import argparse
import hashlib
import json
import os
import mmap
import re
from pathlib import Path
import subprocess
import time

from review_inputs import need


ORIGINAL = b"preview\n"
SAME_SIZE = b"revised\n"
REVISED = b"revised content\n"
STAGED = b"\x00\x01\x02"


def verify_rows(rows, head, revised, legacy):
    if legacy:
        steps = ["switch-shell", "legacy-save", "external-edit", "refresh-save", "finish"]
        states = ["idle", "idle", "preview", "preview", "preview"]
        original, fresh = 2, 4
    else:
        steps = ["ctrl-k", "query", "enter", "down", "up", "escape", "review-save",
                 "external-edit", "confirm-save", "refresh-save", "confirm-save", "escape", "finish"]
        states = ["idle", "idle", "idle", "preview", "preview", "preview", "idle",
                  "preview", "preview", "failed", "preview", "saved", "idle"]
        original, fresh = 3, 10
    need(len(rows) == len(steps), "Missing or duplicate input observations")
    for i, (row, step, state) in enumerate(zip(rows, steps, states)):
        need(type(row["i"]) is int and row["i"] == i and row["step"] == step
             and row["state"] == state and row["autopilot"] is False, "Wrong input sequence")
        need(row["legacy"] is (legacy and i > 0), "Wrong desktop shell")
        need(row["palette"] is (not legacy and i in (1, 2)), "Unexpected palette state")
        if i >= original:
            need(row["tab"] == "Workspace", "Lost Workspace")
        need(("receipt" in row) == (state == "saved"), "Unexpected commit receipt")
        need(("error" in row) == (state == "failed"), "Unexpected failure")
        if state != "preview":
            continue
        binary = not legacy and i == 4
        data = STAGED if binary else (revised if i == fresh else ORIGINAL)
        need(row["writable"] is (not legacy) and row["parent"] == head
             and row["branch"] == "art/pier" and type(row["count"]) is int and row["count"] == 3
             and type(row["staged"]) is int and row["staged"] == 1, "Wrong scope, branch or counts")
        need(row["file"] == ("Staged.bin" if binary else "Notes.txt")
             and row["binary"] is binary and row["edited"] is (i == fresh)
             and row["original"] is (not binary and i != fresh), "Mismatched file preview")
        need(row["sha256"] == hashlib.sha256(data).hexdigest()
             and type(row["bytes"]) is int and row["bytes"] == len(data), "Wrong reviewed bytes")
        need(re.fullmatch("[a-f0-9]{40}", row["tree"]) and
             (row["tree"] == rows[original]["tree"]) == (i != fresh),
             "Reused or prematurely changed Git tree")
    if not legacy:
        need(rows[9]["error"] == "Changed" and re.fullmatch("[a-f0-9]{40}", rows[11]["receipt"]),
             "Stale attempt or renewed receipt did not match")
    return rows[fresh]


def run(binary, out, lfs, same_size=False, legacy=False):
    binary = binary.resolve(strict=True)
    if legacy or same_size:
        with binary.open("rb") as fh, mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ) as image:
            for marker in (b"MAGS_SAVE_LEGACY_READONLY", b"MAGS_SAVE_SAME_SIZE"):
                need(image.find(marker) != -1, "This binary lacks the requested Save Point replay")
    revised = SAME_SIZE if same_size else REVISED
    out = out.resolve()
    out.mkdir()
    root = out / "Lab"
    root.mkdir()
    prefs = root / "Library/Preferences"
    prefs.mkdir(parents=True)
    (root / "Assets").mkdir()
    env = dict(PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
               HOME=str(out), LANG="en_US.UTF-8", XDG_CONFIG_HOME=str(prefs), APPDATA=str(prefs),
               GIT_TERMINAL_PROMPT="0", GIT_ALLOW_PROTOCOL="", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="Save Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="Save Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="review-save", MAGS_CHECK_DRAW="1")

    if same_size:
        env["MAGS_SAVE_SAME_SIZE"] = "1"
    if legacy:
        env["MAGS_SAVE_LEGACY_READONLY"] = "1"

    def git(*args):
        return subprocess.check_output(["git", "--no-optional-locks", *args],
                                       cwd=root, env=env, timeout=10).decode().strip()

    git("init", "-q", "--template=", "-b", "art/pier")
    note = root / "Notes.txt"
    (root / ".mags-disposable").touch()
    (root / ".git/mags-save-fixture").touch()
    if legacy:
        (root / ".git/mags-save-legacy-only").touch()
    (root / ".gitignore").write_text("Library/\n.mags-disposable\n")
    if lfs:
        git("lfs", "version")
        git("config", "filter.lfs.clean", "git-lfs clean -- %f")
        git("config", "filter.lfs.smudge", "git-lfs smudge -- %f")
        git("config", "filter.lfs.required", "true")
        (root / ".gitattributes").write_text("*.glb filter=lfs diff=lfs merge=lfs -text\n")
        git("add", ".gitattributes")
    note.write_text("initial\n")
    git("add", "Notes.txt", ".gitignore")
    git("commit", "-qm", "Clean base")
    head = git("rev-parse", "HEAD")
    note.write_bytes(ORIGINAL)
    (root / "Staged.bin").write_bytes(STAGED)
    git("add", "Staged.bin")
    payload = b"disposable local binary\x00never sent to a remote"
    digest = hashlib.sha256(payload).hexdigest()
    cache = root / ".git/lfs/objects" / digest[:2] / digest[2:4] / digest
    if lfs:
        (root / "Untracked.glb").write_bytes(payload)
    else:
        (root / "Untracked.txt").write_text("untracked\n")
    initial = (root / ".git/index").read_bytes()
    statuses = git("status", "--porcelain")
    step = 2 if legacy else 7

    def unchanged():
        need(not cache.exists(), "Private review populated the project LFS cache")
        need(head == git("rev-parse", "HEAD"), "Branch moved before valid confirmation")
        need(initial == (root / ".git/index").read_bytes(), "Index changed during review")

    log = out / "input.log"

    def samples(final=False):
        records = []
        for line in log.read_text().splitlines(keepends=True):
            if line.startswith("MAGS_SAVE ") and (final or line.endswith("\n")):
                records.append(json.loads(line.split(" ", 1)[1]))
        return records

    edited = False
    stale = False
    with log.open("x") as stream:
        proc = subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            end = time.monotonic() + 50
            while proc.poll() is None:
                need(time.monotonic() < end, "Input run timed out")
                rows = samples()
                if len(rows) > step and not edited:
                    unchanged()
                    need(rows[step]["step"] == "external-edit" and rows[step]["state"] == "preview",
                         "Review never opened")
                    need(note.read_bytes() == ORIGINAL, "Unexpected edit before external change")
                    before = note.stat()
                    note.write_bytes(revised)
                    if same_size:
                        os.utime(note, ns=(before.st_atime_ns, before.st_mtime_ns))
                        need(note.stat().st_size == before.st_size and
                             note.stat().st_mtime_ns == before.st_mtime_ns, "Size or mtime changed")
                    need(git("status", "--porcelain") == statuses, "Changed file names or status")
                    (root / ".git/mags-save-stale").touch()
                    edited = True
                if not legacy and len(rows) >= 10 and not stale:
                    unchanged()
                    need(rows[9].get("error") == "Changed", "Expected visible Changed refusal after stale click, observed " + str(rows[9].get("state")))
                    stale = True
                time.sleep(.04)
            need(proc.returncode == 0, "GPUI process failed")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()

    rows = samples(final=True)
    need(edited and (legacy or stale), "Concurrent edit not exercised")
    plan = verify_rows(rows, head, revised, legacy)
    need(note.read_bytes() == revised and (root / "Staged.bin").read_bytes() == STAGED
         and git("branch", "--show-current") == "art/pier" and not git("remote"),
         "Working files, branch or remote changed")
    if legacy:
        unchanged()
        need(git("status", "--porcelain") == statuses, "Legacy review changed file status")
        print("PASS GPUI legacy Save Point action, read-only Refresh, exact changed bytes and unchanged Git state")
        return
    need(rows[11]["state"] == "saved" and git("rev-parse", "HEAD") == rows[11]["receipt"],
         "Missing verified commit receipt")
    need(git("rev-parse", "HEAD^{tree}") == plan["tree"] and git("rev-parse", "HEAD^") == head,
         "Wrong commit tree or parent")
    need(git("rev-list", "--count", "HEAD") == "2" and not git("status", "--porcelain"),
         "Unexpected commits or changes")
    need(git("show", "HEAD:Notes.txt") == revised.decode().strip(), "Wrong revision saved")
    need(git("branch", "--show-current") == "art/pier" and not git("remote"),
         "Branch or remote changed")
    if lfs:
        pointer = git("show", "HEAD:Untracked.glb")
        need(f"oid sha256:{digest}\nsize {len(payload)}" in pointer and cache.read_bytes() == payload
             and (root / "Untracked.glb").read_bytes() == payload,
             "Reviewed LFS pointer, cache content or working file did not match")
        print("PASS Private preview, exact committed LFS pointer and local object")
    print("PASS GPUI palette, text and binary patches, external edit refused, renewed local commit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/gamedev-studio"))
    parser.add_argument("--lfs", action="store_true", help="Verify local Git LFS filtering and cache isolation")
    parser.add_argument("--same-size", action="store_true", help="Retain changed file size and mtime")
    parser.add_argument("--legacy-readonly", action="store_true", help="The old shell only reviews and refreshes")
    args = parser.parse_args()
    run(args.binary, args.out, args.lfs, args.same_size, args.legacy_readonly)
