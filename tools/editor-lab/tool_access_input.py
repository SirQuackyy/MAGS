"""Offline native Access replay. The Save choice is a form input only.

Use a development build with debug assertions and a saved lab Scene image.
The output directory must be new. The capture callback receives the exact
desktop PID when the selected action's restriction is visible.
"""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import subprocess
import sys
import time

from review_inputs import need
from tool_sound import coords, exact, file, prepare as prepare_offline, snapshot, unique

TOOL = "ability_design"
CAPTURE = "MAGS_ACCESS_VISIBLE"
DONE = "MAGS_ACCESS_DONE"
IDEA = "ideation-generalist"
UNITY = "unity-systems"
AUDIO = "audio-sound"
NO_PROJECT = "Open a project to route work. You can still prepare inputs locally."
NO_GRANT = "Choose a role marked +. A panel or draft cannot grant access."
RESTRICTED = "This role cannot write that design folder. Choose a read action or another role."

# Receipts are recorded before each input. Selecting an action invalidates a
# comparison. Inspecting roles must leave both the payload and the level alone.
STEPS = [
    ("palette", "", None), ("query", "", None), ("locate", "", None),
    ("example", "combat-example", None), ("level", "combat-level", None),
    ("inspect", "access-toggle", None), ("deny", AUDIO, IDEA),
    ("allow", UNITY, AUDIO), ("idea", IDEA, UNITY), ("choose-save", "access-save", IDEA),
    ("blocked", "Restricted", IDEA), ("switch", UNITY, IDEA), ("switch-back", IDEA, UNITY),
    ("restore", "access-template", IDEA), ("refresh", "form-view", IDEA),
    ("fold", "access-toggle", IDEA), ("finish", "", None),
]


def verify(text, settings=False):
    need(len(text) <= 2_000_000 and "panicked at" not in text, "Oversized log or panic")
    lines = [line for line in text.splitlines() if "MAGS_" in line]
    shift = 2 if settings else 0
    need(len(lines) == len(STEPS) + shift + 2 and lines[11 + shift] == CAPTURE and lines[-1] == DONE,
         "Expected one ordered hold and completion without other commands")
    rows = []
    steps = list(enumerate(STEPS))
    if settings:
        steps[6:6] = [(6, ("settings", "access-settings", IDEA)), (6, ("return", "access-back", IDEA))]
    for n, (i, (step, control, role)) in enumerate(steps):
        line = lines[n + (i > 10)]
        need(line.startswith("MAGS_ACCESS "), "Unexpected execution or missing observation")
        row = json.loads(line[len("MAGS_ACCESS "):], object_pairs_hook=unique)
        need(isinstance(row, dict), "Malformed Access receipt")
        hit = row.get("hit")
        need(coords(hit, 2) if control else hit is None, f"Missing or invalid hit at {step}")
        expected = dict(step=step, control=control, hit=hit, click=bool(control and step != "blocked"),
                        tab="Lighting" if i < 3 else "Abilities", palette=i in (1, 2),
                        detail=None if i < 3 else TOOL, still=True, draftIntact=True, form=None)
        if step == "return":
            expected.update(tab="Toolchain", detail=None)
        if i >= 4:
            save = 10 <= i <= 13
            form = dict(action="save" if save else "template", access=None, preview=None)
            if role:
                status, reason = "No project", NO_PROJECT
                if role == AUDIO:
                    status, reason = "No role grant", NO_GRANT
                elif role == IDEA and save:
                    status, reason = "Restricted", RESTRICTED
                form["access"] = dict(role=role, grant=role != AUDIO, worktree=role != IDEA,
                                      status=status, reason=reason)
            if i < 10 or i >= 15:
                level = 20 if 5 <= i <= 9 else 1
                rate = (18 + (10 + 2 * (level - 1)) * .5) / .6
                form["preview"] = dict(example=True, count=5, level=level, target=None,
                                       ability="slash", dps=round(rate, 2), ttk=None, intact=True)
            expected["form"] = form
        need(exact(row, expected), f"Wrong role, action, preview or owner at {step}")
        rows.append(row)
    return rows


def binary_pin(binary, settings=False):
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected a development executable")
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(data[:4] in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a macOS development executable")
        for key in (CAPTURE, DONE, "MAGS_ACCESS_ABORT", "MAGS_ACCESS_HOLD_MS", "access-toggle",
                    ".mags-access-lab", "access-template", "access-save", RESTRICTED):
            need(data.find(key.encode()) >= 0, "Missing opt-in Access harness or policy evidence")
        if settings:
            # An optimized equality comparison can inline the page key. Pin the
            # replay diagnostic instead. The replay still checks the exact
            # page key and the Installed tools section before clicking Back.
            for key in ("MAGS_ACCESS_SETTINGS", "access-settings", "access-back",
                        "missing settings return control", "Installed tools"):
                need(data.find(key.encode()) >= 0, "Missing access settings visit")
        return hashlib.sha256(data).hexdigest()


def prepare(out, capture, hold, settings=False):
    # Reuse the strict private HOME, empty Assets tree and isolated Git config.
    # No other replay marker or phase is present when the process starts.
    lab, env = prepare_offline(out, capture, hold)
    (lab / ".mags-sound-lab").rename(lab / ".mags-access-lab")
    env["MAGS_PIN_PHASE"] = "access"
    env["MAGS_ACCESS_HOLD_MS"] = env.pop("MAGS_SOUND_HOLD_MS")
    if settings:
        env["MAGS_ACCESS_SETTINGS"] = "1"
    return lab, env


def unchanged(lab, baseline, capture):
    need(snapshot(lab) == baseline, "Disposable project changed")
    prefs = lab / "Library/Preferences/gamedev-studio"
    need(json.loads(file(prefs / "editor-tools.json", 1 << 20), object_pairs_hook=unique)
         == dict(favorites=[], recent=[TOOL]), "Unexpected tool history")
    for item in prefs.iterdir():
        body = file(item, 1 << 20)
        need(all(fragment not in body for fragment in
                 (b"Keep the combat request.", b'"action"', b"access_role", b"accessRole")),
             "Persisted a local input or role selection")
    need(file(capture, 16 << 20) == file(lab / "Library/AgentBridge/shots/snapshot.png", 16 << 20),
         "Scene source changed")


def run(args, observe=None):
    need(sys.platform == "darwin", "Use a macOS development build")
    binary = args.binary.resolve(strict=True)
    settings = getattr(args, "settings", False)
    pin = binary_pin(binary, settings)
    out, capture = args.out.absolute(), args.capture.absolute()
    lab, env = prepare(out, capture, args.hold_ms, settings)
    baseline = snapshot(lab)
    log = out / "input.log"
    seen = False
    with log.open("x") as sink:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=sink, stderr=subprocess.STDOUT)
        try:
            start = time.monotonic()
            while app.poll() is None:
                need(time.monotonic() - start < 130, "Access replay timed out")
                text = file(log, 2_000_000).decode(errors="replace")
                need("MAGS_ACCESS_ABORT" not in text and "panicked at" not in text, "Desktop refused the replay")
                if CAPTURE in text.splitlines() and not seen:
                    seen = True
                    if observe:
                        observe(app.pid)
                time.sleep(.08)
            need(app.returncode == 0 and seen, "No live hold marker or failed desktop")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=8)
    rows = verify(file(log, 2_000_000).decode(), settings)
    need(binary_pin(binary, settings) == pin, "Development executable changed")
    unchanged(lab, baseline, capture)
    proof = dict(scope="Offline GPUI. Sample combat preview and role preflight only.",
                 binarySha256=pin, observations=rows, projectUnchanged=True,
                 dispatched=False, draftIntact=True, sessionRoleChanged=False, returnedFromInstalledTools=settings)
    with (out / "verified.json").open("x") as stream:
        json.dump(proof, stream, indent=2)
        stream.write("\n")
    print("PASS role inspection, restricted Save selector, clean preview and unchanged project")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=4000)
    parser.add_argument("--settings", action="store_true", help="Visit Installed tools and return to the same form")
    run(parser.parse_args())
