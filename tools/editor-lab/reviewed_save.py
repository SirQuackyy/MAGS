"""Exercise the Git save point palette and Workspace in a new offline GPUI lab."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need


def run(binary, out, lfs):
    binary = binary.resolve(strict=True)
    out = out.resolve()
    out.mkdir()
    root = out / "Lab"
    root.mkdir()
    prefs = root / "Library/Preferences"
    prefs.mkdir(parents=True)
    (root / "Assets").mkdir()
    env = dict(PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
               HOME=str(out), LANG="en_US.UTF-8", XDG_CONFIG_HOME=str(prefs), APPDATA=str(prefs),
               GIT_TERMINAL_PROMPT="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               GIT_AUTHOR_NAME="Save Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="Save Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="review-save", MAGS_CHECK_DRAW="1")

    def git(*args):
        return subprocess.check_output(["git", "--no-optional-locks", *args],
                                       cwd=root, env=env, timeout=10).decode().strip()

    git("init", "-q", "--template=", "-b", "art/pier")
    note = root / "Notes.txt"
    (root / ".mags-disposable").touch()
    (root / ".git/mags-save-fixture").touch()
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
    note.write_text("preview\n")
    (root / "Staged.bin").write_bytes(b"\x00\x01\x02")
    git("add", "Staged.bin")
    payload = b"disposable local binary\x00never sent to a remote"
    digest = hashlib.sha256(payload).hexdigest()
    cache = root / ".git/lfs/objects" / digest[:2] / digest[2:4] / digest
    if lfs:
        (root / "Untracked.glb").write_bytes(payload)
    else:
        (root / "Untracked.txt").write_text("untracked\n")
    initial = (root / ".git/index").read_bytes()

    def unchanged():
        need(not cache.exists(), "Private review populated the project LFS cache")
        need(head == git("rev-parse", "HEAD"), "Branch moved before valid confirmation")
        need(initial == (root / ".git/index").read_bytes(), "Index changed during review")

    log = out / "input.log"

    def samples():
        return [json.loads(l.split(" ", 1)[1]) for l in log.read_text().splitlines()
                if l.startswith("MAGS_SAVE ") and l.endswith("}")]

    edited = False
    stale = False
    with log.open("x") as stream:
        proc = subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            end = time.monotonic() + 50
            while proc.poll() is None:
                need(time.monotonic() < end, "Input run timed out")
                rows = samples()
                if len(rows) >= 8 and not edited:
                    unchanged()
                    need(rows[7]["step"] == "external-edit" and rows[7]["state"] == "preview",
                         "Review never opened")
                    note.write_text("revised content\n")
                    (root / ".git/mags-save-stale").touch()
                    edited = True
                if len(rows) >= 10 and not stale:
                    unchanged()
                    need(rows[9].get("error") == "Changed", "Stale confirmation was accepted")
                    stale = True
                time.sleep(.04)
            need(proc.returncode == 0, "GPUI process failed")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()

    rows = samples()
    need(len(rows) == 13 and [r["i"] for r in rows] == list(range(13)), "Missing input observations")
    need(edited and stale, "Concurrency guard not exercised")
    need(rows[1]["palette"] and rows[2]["palette"] and not rows[3]["palette"],
         "Palette selection did not finish")
    need(all(r["tab"] == "Workspace" for r in rows[3:]), "Lost Workspace")
    need(all(not r["autopilot"] for r in rows), "Autopilot changed")
    need(rows[3]["original"] and rows[4]["binary"] and rows[5]["original"],
         "Up/down did not reveal the reviewed text and binary patches")
    need(rows[6]["state"] == rows[12]["state"] == "idle", "Escape did not close review or receipt")
    need(rows[3]["tree"] == rows[7]["tree"], "Cancelling changed the candidate")
    old, plan = rows[7], rows[10]
    need(plan["edited"] and plan["tree"] != old["tree"] and plan["parent"] == head,
         "The second preview reused stale content")
    need(plan["branch"] == "art/pier" and plan["count"] == 3 and plan["staged"] == 1,
         "Branch or dirty counts did not match")
    need(rows[11]["state"] == "saved" and git("rev-parse", "HEAD") == rows[11]["receipt"],
         "Missing verified commit receipt")
    need(git("rev-parse", "HEAD^{tree}") == plan["tree"] and git("rev-parse", "HEAD^") == head,
         "Wrong commit tree or parent")
    need(git("rev-list", "--count", "HEAD") == "2" and not git("status", "--porcelain"),
         "Unexpected commits or changes")
    need(git("show", "HEAD:Notes.txt") == "revised content", "Wrong revision saved")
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
    args = parser.parse_args()
    run(args.binary, args.out, args.lfs)
