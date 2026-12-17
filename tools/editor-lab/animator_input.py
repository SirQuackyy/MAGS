"""Run native Animator card input with a fresh, disconnected two-shot Studio.

python3 -B tools/editor-lab/animator_input.py --binary /path/to/debug-desktop --out /new/evidence
The output directory must not exist. The parent verifies the script inode,
mtime and bytes outside MAGS. No Unity project, provider, build or save is used.
--retention also exercises the app-level revision transition and protected
Save, Build and Camera actions. The original GPUI clicks stay unchanged.
--timing exercises key alignment, one-frame nudges and text Undo before staging.
"""
import argparse
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import subprocess
import sys

from review_inputs import need

SCRIPT = b"""# Animator input fixture
name = "lookout"
[[shot]]
id = "wide"
duration = 2.0
subject = "Harbor"
[[shot]]
id = "gate"
duration = 3.0
subject = "Pier"
"""
# Each state follows the specified inputs. Order, identity, and exact dirty
# transitions distinguish a real history round trip from a final-state check.
STEPS = [
    ([], "start", "closed", 0),
    (["add"], "add", "form", 0),
    (["target", "name", "time"], "filled", "form", 0),
    (["review"], "review", "review", 0),
    (["apply"], "apply", "closed", 1),
    ([], "undo", "closed", 0),
    ([], "redo", "closed", 1),
    (["remove"], "review-remove", "remove", 1),
    (["script"], "stale", "stale", 0),
    (["cancel"], "cancel", "closed", 0),
    (["script"], "redo-after-cancel", "closed", 1),
    ([], "finish", "closed", 0),
]


RETENTION = ("departed", "restored", "save", "build", "camera")


TIMING = (
    ("open", "timing", .625, 2625, 0),
    ("forward", "frame-next", 19.75 / 30, 2658, 0),
    ("undo", None, .625, 2625, 0),
    ("redo", None, 19.75 / 30, 2658, 0),
    ("back", "frame-prev", .625, 2625, 0),
    ("first", "key-prev", 0.0, 2000, 1),
    ("last", "key-next", 3.0, 5000, 2),
)


def verify(log, retention=False, timing=False):
    need(not (retention and timing), "Run each optional replay in its own disposable fixture")
    lines = iter(line for line in log.splitlines() if line.startswith("MAGS_"))
    count = 0
    staged = None

    def clicked(target, step):
        nonlocal count
        tag, _, body = next(lines, "").partition(" ")
        need(tag == "MAGS_ANIMATOR_CLICK", f"Expected a {target} click before {step}, got {tag}")
        click = json.loads(body)
        need(click["id"] == "cs-trigger-" + target, f"Wrong painted target before {step}")
        x, y = click["x"], click["y"]
        l, t, r, b = click["viewport"]
        need(all(type(n) in (int, float) and math.isfinite(n) for n in (x, y, l, t, r, b))
             and 0 < x and 0 < y and l + 4 < x < r - 4 and t + 4 < y < b - 4,
             f"Click outside the shot viewport before {step}")
        count += 1

    for clicks, step, stage, cues in STEPS:
        for target in clicks:
            clicked(target, step)
        tag, _, body = next(lines, "").partition(" ")
        need(tag == "MAGS_ANIMATOR_STATE", f"Expected {step} observation, got {tag}")
        expected = dict(step=step, stage=stage, cues=cues, dirty=bool(cues), shot="gate",
                        diskCurrent=True, busy=False, built=False)
        state = json.loads(body)
        if timing and cues:
            expected["stagedMs"] = 5000
            staged = state.get("stagedMs")
        need(json.dumps(state, sort_keys=True) == json.dumps(expected, sort_keys=True),
             f"Wrong Animator state after {step}")
        if timing and step == "filled":
            for action, target, local, tick, key in TIMING:
                if target:
                    clicked(target, action)
                tag, _, body = next(lines, "").partition(" ")
                need(tag == "MAGS_ANIMATOR_TIMING", f"Missing timing after {action}")
                expected = dict(step=action, shot=local, timelineMs=tick, key=key,
                                enabled=[key != 1, key != 2, key != 1, key != 2],
                                dirty=False, controllerChecked=False)
                need(json.dumps(json.loads(body), sort_keys=True) == json.dumps(expected, sort_keys=True),
                     f"Wrong cue time, disabled control or state after {action}")
        if retention and step == "filled":
            for event in RETENTION:
                need(next(lines, "") == f"MAGS_ANIMATOR_RETENTION {event}",
                     f"Missing or out-of-order application guard receipt for {event}")
    need(next(lines, "") == "MAGS_ANIMATOR_DONE" and next(lines, None) is None,
         "Missing completion or extra activity")
    result = {"clicks": count, "observations": len(STEPS), "shot": "gate",
              "scope": "Native GPUI and local Studio. In-memory script only. Unity disconnected."}
    if timing:
        result.update(timingChecks=len(TIMING), stagedTriggerMs=staged,
                      timingScope="Offline camera preset keys and a field-only Undo/Redo before trigger review.")
    if retention:
        result.update(applicationChecks=list(RETENTION),
                      retentionScope="Application-level revision leave and return, then Save, Build and Camera guards.")
    return result


def fingerprint(script):
    need(script.is_file() and not script.is_symlink(), "Missing fixture script")
    status = script.stat()
    return status.st_dev, status.st_ino, status.st_mtime_ns, status.st_ctime_ns, script.read_bytes()


def run(binary, out, preview_seconds=0, retention=False, timing=False):
    need(not (retention and timing), "Choose one optional replay")
    need(sys.platform == "darwin", "Use a macOS development desktop")
    binary = binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected an executable development desktop")
    with binary.open("rb") as stream:
        need(stream.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a macOS executable")
        with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
            for marker in (b"MAGS_ANIMATOR_BLOCKED", b"MAGS_ANIMATOR_DONE", b".mags-animator-test"):
                need(data.find(marker) >= 0, "Missing opt-in development test driver")
            if retention:
                need(data.find(b"MAGS_ANIMATOR_RETENTION") >= 0, "Missing draft retention driver")
            if timing:
                need(data.find(b"MAGS_ANIMATOR_TIMING") >= 0, "Missing Animator timing driver")
            binary_hash = hashlib.sha256(data).hexdigest()
    out = out.resolve()
    out.mkdir(mode=0o700)
    lab = out / "AnimatorLab"
    script = lab / "Design/cutscenes/lookout.toml"
    script.parent.mkdir(parents=True)
    script.write_bytes(SCRIPT)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    (lab / ".mags-animator-test").touch()
    baseline = fingerprint(script)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(out),
               XDG_CONFIG_HOME=str(out / "prefs"), XDG_DATA_HOME=str(out / "data"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_EDITOR_START="storyboard",
               MAGS_CHECK_INPUT="story-animator", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1")
    if retention:
        env["MAGS_ANIMATOR_RETENTION"] = "1"
    if timing:
        env["MAGS_ANIMATOR_TIMING"] = "1"
    if preview_seconds:
        env["MAGS_ANIMATOR_PREVIEW_SECONDS"] = str(preview_seconds)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       timeout=80, check=True)
    need(fingerprint(script) == baseline, "Fixture script was saved or replaced")
    need(list((lab / "Design/cutscenes").iterdir()) == [script], "Unexpected script or preview output")
    need((lab / ".gamedev-studio/studio.db").is_file(), "Missing disposable Studio database")
    need(not list((lab / "Assets").iterdir()) and not (lab / "Library").exists()
         and not (lab / "ProjectSettings").exists(), "Unexpected project or Unity output")
    result = verify(log.read_text(), retention=retention, timing=timing)
    result.update(binarySha256=binary_hash, logSha256=hashlib.sha256(log.read_bytes()).hexdigest(),
                  scriptSha256=hashlib.sha256(SCRIPT).hexdigest(), diskUnchanged=True)
    (out / "verified.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--preview-seconds", type=int, default=0, choices=range(7),
                        help="Hold the filled form and review before each click for a manual capture")
    parser.add_argument("--retention", action="store_true",
                        help="Also check revision rebinding and the Save, Build and Camera guards")
    parser.add_argument("--timing", action="store_true",
                        help="Align the trigger to the last camera key, checking frame steps and Undo")
    args = parser.parse_args()
    run(args.binary, args.out, args.preview_seconds, args.retention, args.timing)
