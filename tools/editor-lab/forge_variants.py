"""Native offline Forge approvals on macOS. Every write stays in a fresh Git fixture."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from review_inputs import need, sample_file


def sha(data):
    return hashlib.sha256(data).hexdigest()


def glb_payload(data):
    return data[20 + int.from_bytes(data[12:16], "little"):]


def run(args):
    binary = args.binary.resolve(strict=True)
    sample = args.sample.resolve(strict=True)
    out = args.out.resolve()
    need(sys.platform == "darwin" and binary.is_file(), "Use the Mac development build")
    need((sample / ".mags-disposable").is_file() and not (sample / "ProjectSettings").exists(),
         "Use the offline pier media sample")
    need(not out.is_relative_to(sample), "Choose a new output outside the sample")
    out.mkdir()
    root = out / "Project"
    assets = root / "Assets"
    shots = root / "Library/AgentBridge/shots"
    assets.mkdir(parents=True)
    shots.mkdir(parents=True)
    (root / ".mags-disposable").touch()
    shutil.copyfile(args.capture, shots / "snapshot.png")
    names = ("01  Pier before.png", "02  Beacon lit.png", "03  Lantern.glb",
             "04  Pier chime.wav", "05  Lantern notes.md", "06  Pier playtest.mp4")
    for name in names:
        shutil.copyfile(sample_file(sample / "Assets", name), assets / name)
    originals = {name: sha((assets / name).read_bytes()) for name in names}
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(out), LANG="en_US.UTF-8",
               XDG_CONFIG_HOME=str(out / "prefs"), GIT_ALLOW_PROTOCOL="", GIT_TERMINAL_PROMPT="0",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_COUNT="1",
               GIT_CONFIG_KEY_0="core.hooksPath", GIT_CONFIG_VALUE_0=os.devnull,
               GIT_AUTHOR_NAME="Forge Lab", GIT_AUTHOR_EMAIL="lab@example.invalid",
               GIT_COMMITTER_NAME="Forge Lab", GIT_COMMITTER_EMAIL="lab@example.invalid",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_EDITOR_START="project", MAGS_CHECK_INPUT="forge-variants", MAGS_FORGE_LAB="1")

    if os.environ.get("MAGS_CHECK_DRAW") == "1":
        env["MAGS_CHECK_DRAW"] = "1"

    def git(*argv):
        return subprocess.check_output(["git", *argv], cwd=root, env=env, timeout=15)

    def head():
        return git("rev-parse", "HEAD").decode().strip()

    git("init", "-q", "--template=", "-b", "art/forge")
    (root / ".git/mags-allow-forge").touch()
    (root / ".gitignore").write_text("/_Staging/\n/Library/\n/.mags-*\n")
    git("add", ".gitignore", "Assets")
    git("commit", "-qm", "Disposable pier media")
    (root / "Unrelated.txt").write_text("unrelated")
    git("add", "Unrelated.txt")
    base = head()

    def replay(task, count, name=None):
        log = out / ((name or task) + ".log")
        with log.open("x") as stream:
            subprocess.run([binary], cwd=out, env=dict(env, MAGS_FORGE_TEST=task),
                           stdout=stream, stderr=subprocess.STDOUT, timeout=35, check=True)
        trace = [json.loads(line.removeprefix("MAGS_FORGE ")) for line in log.read_text().splitlines()
                 if line.startswith("MAGS_FORGE ")]
        need(len(trace) == count and trace[-1]["step"] == "finish", "Incomplete trace in " + log.name)
        need(all(t["scene"] and not t["busy"] and not t["error"] for t in trace), log.name)
        need(all(t["ready"] for t in trace if t["take"] is not None), "Unrendered take in " + log.name)
        need(all(sha((assets / n).read_bytes()) == h for n, h in originals.items()), "Source edited")
        need(git("diff", "--cached", "--name-only") == b"Unrelated.txt\n"
             and git("show", ":Unrelated.txt") == b"unrelated", "Unrelated staging changed")
        print(log.name, len(trace), "observations", trace[-1]["take"], head(), flush=True)
        return trace

    def verify_commit(trace, parent, ext):
        item = trace[-1]
        need(item["receipt"] == head() and git("rev-parse", "HEAD^").decode().strip() == parent
             and not item["pending"] and item["current"] == item["sha"], "Commit mismatch")
        paths = git("diff", "--name-only", parent, head()).decode().splitlines()
        target, = [p for p in paths if p.endswith(ext)]
        need(target.startswith("Assets/_Project/") and "/forge/" in target, "Wrong destination")
        allowed = {target} | {str(p) + ".meta" for p in (Path(target), *Path(target).parents)
                              if str(p).startswith("Assets/")}
        need(set(paths) <= allowed, "Unexpected commit scope")
        data = (root / target).read_bytes()
        need(sha(data) == item["sha"] and git("show", "HEAD:" + target) == data, "Changed bytes")
        need(not any(p.is_file() for p in (root / "_Staging").rglob("*")), "Stale staging file")
        return root / target

    a = replay("stage", 12)
    need(a[1]["take"] == "Copper" and a[2]["take"] == "Glacier"
         and a[3]["view"][1] != a[2]["view"][1] and a[4]["view"][2] > a[3]["view"][2]
         and not a[4]["grid"] and all(e["grid"] for e in a[5:])
         and a[6]["wire"] and a[7]["wire"] and not a[8]["wire"]
         and a[8]["view"] == a[4]["view"] and a[8]["take"] == "Jade", "Camera or wireframe lost")
    staged, = (root / "_Staging").rglob("*.glb")
    need(head() == base and a[-2]["confirm"] and not a[-1]["confirm"]
         and a[-1]["pending"] == a[-1]["sha"] == sha(staged.read_bytes()), "Cancel mutated review")
    git("checkout", "-qb", "different-branch")
    stale = replay("stale", 5)
    need(stale[2]["pending"] == a[-1]["pending"] and not stale[2]["approve"] and not stale[-1]["pending"] and head() == base, "Stale branch")
    git("checkout", "-q", "art/forge")
    a = replay("stage", 12, "restage")
    b = replay("approve", 6)
    need(b[1]["sha"] == a[-1]["pending"] == b[-1]["sha"] and b[1]["approve"]
         and b[2]["take"] == "Original" and not b[2]["approve"] and b[3]["approve"]
         and b[-2]["confirm"], "Lost decision identity across restart or A/B")
    target = verify_commit(b, base, ".glb")
    need(glb_payload(target.read_bytes()) == glb_payload((assets / names[2]).read_bytes()), "Changed geometry")
    meta = target.with_suffix(".glb.meta").read_bytes()
    prev = head()
    receipt = replay("receipt", 2)[-1]
    need(receipt["receipt"] == prev and receipt["take"] == "Jade" and head() == prev, "Restart replay")
    c = replay("replace", 9)
    need(c[4]["approve"] and not c[5]["approve"] and c[6]["approve"]
         and c[4]["sha"] == c[6]["sha"] == c[4]["pending"]
         and c[5]["sha"] == c[5]["current"] == receipt["sha"]
         and c[4]["view"] == c[5]["view"] == c[6]["view"], "Replacement comparison lost its target")
    need(verify_commit(c, prev, ".glb") == target and target.with_suffix(".glb.meta").read_bytes() == meta
         and c[-1]["take"] == "Copper" and c[-1]["history"] == 2, "Replacement or identity lost")
    # An art revision can make the imported take impossible to regenerate.
    # Only replace the source inside this disposable fixture, then restore it.
    source = assets / names[2]
    original = source.read_bytes()
    changed = git("show", prev + ":" + target.relative_to(root).as_posix())
    need(changed != original and changed != target.read_bytes(), "Need three distinct versions")
    prev = head()
    try:
        source.write_bytes(changed)
        originals[names[2]] = sha(changed)
        edited = replay("new-source", 8)
        need(edited[3]["approve"] and not edited[4]["approve"] and edited[5]["approve"]
             and edited[4]["take"] == "In project" and edited[4]["sha"] == sha(target.read_bytes())
             and edited[3]["sha"] == edited[5]["sha"] == edited[4]["pending"]
             and not edited[-1]["pending"] and head() == prev
             and sha(target.read_bytes()) == c[-1]["sha"], "Changed source confused the project copy")
    finally:
        source.write_bytes(original)
        originals[names[2]] = sha(original)
    image = replay("image", 9)
    need(image[3]["fill"] and image[4]["fill"] and not image[5]["fill"]
         and not image[-1]["pending"] and not image[-1]["receipt"] and head() == prev, "Image discard")
    verify_commit(replay("approve-image", 7), prev, ".png")
    prev = head()
    audio = replay("audio", 8)
    need(audio[3]["view"][2] == 1 and audio[4]["view"][2] == 0, "Audio switch did not stop")
    verify_commit(audio, prev, ".wav")
    print("PASS native previews, branch switch, staging, cancellation, restart, A/B, approval and replacement")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sample", type=Path)
    parser.add_argument("capture", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/gamedev-studio"))
    run(parser.parse_args())
