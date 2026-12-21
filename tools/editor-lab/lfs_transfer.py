"""Native Workspace input against a new, offline bare Git LFS origin."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from review_inputs import need


def run(binary, out, project=False, partial=False):
    need(not (project and partial), "Choose either Project handoff or partial transfer")
    binary = binary.resolve(strict=True)
    out = out.resolve()
    need(sys.platform == "darwin" and shutil.which("git-lfs"), "Requires macOS and git-lfs")
    out.mkdir()
    root = out / "Lab"
    remote = out / "origin.git"
    env = dict(PATH="/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
               HOME=str(out), LANG="en_US.UTF-8", XDG_CONFIG_HOME=str(out / "prefs"),
               GIT_TERMINAL_PROMPT="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
               GIT_AUTHOR_NAME="LFS Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="LFS Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="project-lfs" if project else "lfs-fetch", MAGS_CHECK_DRAW="1")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=root, env=env, timeout=10)

    root.mkdir()
    git("init", "--bare", "--template=", "-q", str(remote))
    git("init", "-q", "--template=", "-b", "art/pier")
    git("remote", "add", "origin", "file://" + str(remote))
    (root / ".mags-disposable").touch()
    (root / ".git/mags-lfs-fixture").touch()
    (root / "Assets").mkdir()
    paths = []
    pair = [("Beacon", b"one approved beacon"), ("Lantern", b"unselected lantern")]
    if partial:
        pair[1] = ("Lantern", b"second approved lantern")
    if project:
        pair = [("Alpha/Lantern", b"one unselected prop"), ("Zeta/Lantern", b"one approved prop")]
    for name, data in pair:
        digest = hashlib.sha256(data).hexdigest()
        rel = Path("lfs/objects", digest[:2], digest[2:4], digest)
        paths.append(rel)
        (remote / rel).parent.mkdir(parents=True)
        if not partial or len(paths) == 1:
            (remote / rel).write_bytes(data)
        file = root / "Assets" / (name + ".glb")
        file.parent.mkdir(exist_ok=True)
        file.write_text(
            f"version https://git-lfs.github.com/spec/v1\noid sha256:{digest}\nsize {len(data)}\n")
    if project:
        # The target must be on page two in Workspace. Identical basenames,
        # identical pointer content at another path and unrelated staged work.
        (root / "0-Index").mkdir()
        for n in range(6):
            (root / f"0-Index/{n}.ptr").write_bytes(file.read_bytes())
        (root / "Notes.txt").write_bytes(b"original")
        git("add", "0-Index", "Notes.txt")
    git("add", "Assets")
    git("commit", "-qm", "Indexed LFS pointers")
    (root / ("Notes.txt" if project else "Assets/Beacon.glb")).write_bytes(b"artist edit")
    (root / "Staged.txt").write_bytes(b"unrelated staging")
    git("add", "Staged.txt")

    def state():
        return (git("rev-parse", "HEAD"), git("ls-files", "-s"), git("diff", "--binary"),
                (root / ".git/index").read_bytes(), (root / "Staged.txt").read_bytes(),
                [(p.relative_to(root), p.read_bytes())
                 for p in sorted((root / "Assets").rglob("*")) if p.is_file()])

    if partial:
        from lfs_partial import run_partial
        run_partial(binary, out, env, state, paths, pair[1][1])
        return
    if project:
        test_handoff(binary, out, env, git, state, file, paths)
        return

    before = state()
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       check=True, timeout=45)
    rows = [l.split() for l in log.read_text().splitlines() if l.startswith("MAGS_LFS_STEP ")]
    need(len(rows) == 13, "Missing native input observations")
    for index, row in enumerate(rows):
        need(int(row[1]) == index, "Out-of-order input")
    need(rows[5][3:] == ["3", "0", "idle", "None"], "Review ran before local verification")
    need(rows[6][5:] == ["idle", "Some(Missing)"], "Missing object was not reported")
    need(rows[7][5:] == ["review", "Some(Missing)"], "Download review did not open")
    need(rows[8][4:6] == ["1", "idle"] and rows[9][4:6] == ["0", "idle"], "Old consent survived navigation")
    need(rows[10][5:] == ["review", "Some(Missing)"], "Wrong confirmation target")
    need(rows[11][5:] == ["saved", "Some(Matched)"] and rows[12][5:] == ["idle", "Some(Matched)"],
         "Transfer or independent local recheck failed")
    need(state() == before, "Commit, index or working files changed")
    need((root / ".git" / paths[0]).read_bytes() == (remote / paths[0]).read_bytes(),
         "Incorrect cache content")
    need(not (root / ".git" / paths[1]).exists(), "Downloaded an unselected object")
    print("PASS Workspace input, review invalidation, one verified LFS object, unchanged checkout")


def test_handoff(binary, out, env, git, state, target, objects):
    root = out / "Lab"
    selected = target.relative_to(root).as_posix()
    cache = root / ".git"
    original = target.read_bytes()

    def replay(name, reject=True):
        before = state()
        log = out / f"{name}.log"
        settings = dict(env)
        if reject:
            settings["MAGS_POINTER_REJECT"] = "1"
        with log.open("x") as stream:
            subprocess.run([binary], cwd=out, env=settings, stdout=stream, stderr=subprocess.STDOUT,
                           check=True, timeout=75)
        need(state() == before, f"{name} changed the index, commit or files")
        rows = [json.loads(line.removeprefix("MAGS_POINTER "))
                for line in log.read_text().splitlines() if line.startswith("MAGS_POINTER ")]
        need(len(rows) == (6 if reject else 15), f"{name} missed GPUI input observations")
        need(rows[3]["selected"] == selected, f"{name} selected a different file")
        if reject:
            need(all(r["tab"] == "Home" and r["linked"] is None and r["check"] is None
                     and r["status"] == "idle" and r["state"] == "Unlisted" for r in rows[4:]),
                 f"{name} enabled a stale or ambiguous pointer")
            need(not any((cache / obj).exists() for obj in objects), f"{name} transferred an object")
        return rows

    target.write_bytes(original.replace(objects[1].name.encode(), objects[0].name.encode()))
    replay("wrong-hash")
    target.write_bytes(original.split(b"size ")[0] + b"size 12345\n")
    replay("wrong-size")
    target.write_bytes(original)
    oid = git("rev-parse", "HEAD:" + selected).strip().decode()
    git("update-index", "--force-remove", "--", selected)
    replay("missing-path")
    # Conflict stages can carry the same bytes, yet none is the resolved asset.
    conflict = "".join(f"100644 {oid} {n}\t{selected}\n" for n in (1, 2, 3))
    subprocess.run(["git", "update-index", "--index-info"], input=conflict.encode(),
                   cwd=root, env=env, check=True, timeout=10)
    need(git("ls-files", "-u", "--", selected).count(b"\n") == 3, "Missing conflict stages")
    replay("unmerged")
    git("add", "--", selected)

    rows = replay("input", reject=False)
    for n in (4, 5, 6, 7, 10, 11, 12, 13, 14):
        row = rows[n]
        need(row["tab"] == "Workspace" and row["view"] == 3 and row["index"] == 7
             and row["linked"] == selected and row["exact"], f"Wrong Workspace pointer at {n}")
    for n in (4, 5, 10):
        need(rows[n]["status"] == "idle" and rows[n]["check"] is None,
             "Handoff checked the object automatically or reused consent")
    for n in (6, 11):
        need(rows[n]["status"] == "idle" and rows[n]["check"] == "Missing",
             "Missing cache was not independently verified")
        need(rows[n + 1]["status"] == "review", "Explicit review did not open")
    need(rows[13]["status"] == "saved" and rows[14]["status"] == "idle"
         and rows[13]["check"] == rows[14]["check"] == "Matched", "Local verification failed")
    need((cache / objects[1]).read_bytes() == (out / "origin.git" / objects[1]).read_bytes(),
         "Wrong cache bytes")
    need(not (cache / objects[0]).exists(), "Fetched the wrong Lantern.glb")
    print("PASS Project to Workspace, same-name page two, four refusals, fresh consent, one cache object")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/gamedev-studio"))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--partial", action="store_true", help="Two local transfers and a reviewed retry after one fails")
    mode.add_argument("--project", action="store_true", help="Replay the Project to Workspace handoff")
    args = parser.parse_args()
    run(args.binary, args.out, args.project, args.partial)
