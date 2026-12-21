"""Exercise the Playtest journal against a fresh offline Git fixture.

Only a local development desktop is launched. No Unity install or project
is needed. The test results and a checkout change during one run are simulated.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import stat
import subprocess

from review_inputs import need

PREFIX = "MAGS_QA_INPUT "
STEPS = (("disabled", None, "qa-disabled"), ("stale", None, "qa-stale"),
         ("linked", 6, "qa-linked"), ("event", 5, "qa-link"),
         ("return", 3, "qa-link"), ("done", 5, "qa-link"))


def snapshot(root):
    """Include Git's index, refs and objects, file identity, times and exact bytes."""
    need(root.resolve(strict=True) == root and root.is_dir(), "Invalid fixture root")
    seen = {}
    for item in (root, *root.rglob("*")):
        metadata = item.lstat()
        directory = stat.S_ISDIR(metadata.st_mode)
        need(directory or stat.S_ISREG(metadata.st_mode) and metadata.st_size < 1_000_000,
             "Unexpected link, device or oversized file")
        need(len(seen) < 256, "Unexpected fixture contents")
        digest = None if directory else hashlib.sha256(item.read_bytes()).hexdigest()
        seen[str(item.relative_to(root))] = (metadata.st_mode, metadata.st_ino, metadata.st_mtime_ns, digest)
    return seen


def prepare(out):
    need(not os.path.lexists(out), "Use a fresh output directory")
    out.mkdir(mode=0o700)
    root = out.resolve(strict=True) / "Lab"
    root.mkdir(mode=0o700)
    (root / ".mags-disposable").touch()
    (root / ".mags-qa-offline").touch()
    (root / "Assets").mkdir()
    note = root / "Assets/fixture.txt"
    prefs = str(root.parent / "preferences")
    env = dict(HOME=str(root.parent), XDG_CONFIG_HOME=prefs, APPDATA=prefs, LANG="en_US.UTF-8",
               PATH="/usr/bin:/bin", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_TERMINAL_PROMPT="0", GIT_OPTIONAL_LOCKS="0")

    def git(*args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=qa@example.invalid",
             "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", *args],
            cwd=root, env=env, text=True, timeout=10).strip()

    git("init", "--quiet", "--template=")
    candidates = []
    for n in (1, 2):
        note.write_text(f"Offline test candidate {n}\n")
        git("add", "--", ".mags-disposable", ".mags-qa-offline", "Assets/fixture.txt")
        git("commit", "--quiet", "-m", f"Fixture {n}")
        candidates.append(git("rev-parse", "--verify", "HEAD"))
    prior, head = candidates
    need(prior != head and git("rev-parse", "HEAD^") == prior and git("status", "--porcelain") == "",
         "Missing independent fixture Git revisions")
    env.update(MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="playtest-qa", MAGS_QA_HEAD=head, MAGS_QA_PRIOR=prior)
    return root, env


def verify(trace, head):
    need(re.fullmatch("[0-9a-f]{40}", head), "Expected exact Git revision")
    need(not any(s in trace for s in ("MAGS_RECEIPT", "MAGS_INPUT_GUARD", "MAGS_INPUT_TIMEOUT", "panicked at",
                                      "omit fixture details", "omit fixture frames")), "Unexpected bridge or failure output")
    lines = [line for line in trace.splitlines() if line.startswith("MAGS_QA_")]
    need(lines and lines.pop() == "MAGS_QA_DONE" and len(lines) == len(STEPS)
         and all(line.startswith(PREFIX) for line in lines), "Unexpected or incomplete replay")
    rows = []
    for line, (stage, selected, target) in zip(lines, STEPS):
        row = json.loads(line.removeprefix(PREFIX))
        link = {3: 5, 5: 3}.get(selected)
        detail = None
        if selected == 3:
            detail = dict(key="W", down=True, head=head)
        if selected in (5, 6):
            matched = selected == 5
            detail = dict(names=["Fixture.LightEnabled" if matched else "Fixture.ChangedCheckout"],
                          counts=[7, 1, 0, 0], alert=True, head=head if matched else None,
                          candidate="Git " + head[:12] if matched else "Unpinned · Git changed")
        expected = dict(stage=stage, before=selected, target=target, link=link, detail=detail, events=6,
                        connected=False, busy=False, capture=False, click=stage != "done")
        for k in ("center", "size"):
            v = row.get(k)
            need(isinstance(v, list) and len(v) == 2 and all(type(f) in (int, float) and math.isfinite(f)
                                                           and 0 < f < 32768 for f in v), "Invalid measured target")
            expected[k] = v
        need(row["size"][0] >= 12 and row["size"][1] >= 8
             and json.dumps(row, sort_keys=True) == json.dumps(expected, sort_keys=True), f"Incorrect {stage} receipt")
        rows.append(row)
    return rows


def run(out, binary, reload=False):
    need(binary.is_file() and not binary.is_symlink() and os.access(binary, os.X_OK), "Use a local executable")
    root, env = prepare(out)
    if reload:
        env["MAGS_QA_RELOAD"] = "1"
    before = snapshot(root)
    log = root.parent / "input.log"
    with log.open("x") as output, subprocess.Popen([binary.resolve(strict=True)], cwd=root.parent, env=env,
                                                    stdout=output, stderr=subprocess.STDOUT) as proc:
        try:
            (root.parent / "app.pid").write_text(f"{proc.pid}\n")
            proc.wait(timeout=52)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and log.stat().st_size <= 4_000_000, "Desktop failed")
    need(before == snapshot(root), "Fixture Git or project changed during inspection")
    trace = log.read_text()
    rows = verify(trace, env["MAGS_QA_HEAD"])
    report = dict(scope="Native desktop, synthetic QA and revision change, no Editor or gameplay",
                  head=env["MAGS_QA_HEAD"], prior=env["MAGS_QA_PRIOR"], unchanged=len(before), steps=rows)
    if reload:
        from playtest_reload import verify_reload
        report["reload"] = verify_reload(trace)
        report["scope"] += ", in-memory synthetic image pairs and capture loss, same-window reconnect"
        print("PASS · paired thumbnail hashes before and after reconnect, missing packets still unavailable")
    with (root.parent / "verified.json").open("x") as result:
        print(json.dumps(report, indent=2), file=result)
    print(f"PASS · {len(rows)} observations, 5 clicks, {len(before)} unchanged paths, offline fixture only")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("out", type=Path)
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--reload", action="store_true", help="Exercise capture loss and same-window reconnect")
    opts = p.parse_args()
    run(opts.out, opts.binary, opts.reload)
