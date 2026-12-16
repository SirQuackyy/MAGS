"""Native Workspace input against a new, offline bare Git LFS origin."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys

from review_inputs import need


def run(binary, out):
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
               MAGS_CHECK_INPUT="lfs-fetch", MAGS_CHECK_DRAW="1")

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
    for name, data in [("Beacon", b"one approved beacon"), ("Lantern", b"unselected lantern")]:
        digest = hashlib.sha256(data).hexdigest()
        rel = Path("lfs/objects", digest[:2], digest[2:4], digest)
        paths.append(rel)
        (remote / rel).parent.mkdir(parents=True)
        (remote / rel).write_bytes(data)
        (root / "Assets" / (name + ".glb")).write_text(
            f"version https://git-lfs.github.com/spec/v1\noid sha256:{digest}\nsize {len(data)}\n")
    git("add", "Assets")
    git("commit", "-qm", "Two indexed LFS pointers")
    (root / "Assets/Beacon.glb").write_bytes(b"artist edit")
    (root / "Staged.txt").write_bytes(b"unrelated staging")
    git("add", "Staged.txt")

    def state():
        return (git("rev-parse", "HEAD"), git("ls-files", "-s"), git("diff", "--binary"),
                [(p.name, p.read_bytes()) for p in sorted((root / "Assets").iterdir())])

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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/gamedev-studio"))
    args = parser.parse_args()
    run(args.binary, args.out)
