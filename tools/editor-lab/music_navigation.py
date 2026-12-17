"""Run a silent, disconnected Music keyboard replay in a new private desktop lab."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from playtest_qa import snapshot
from review_inputs import need

PREFIX = "MAGS_MUSIC_KEYS "
STEPS = """
wrong focus empty-m first mute held-m next solo held-s ime-next held-next edge previous up held-left
arm-space held-space space rearm late-space ime-escape escape late-escape
open-field compose text-next text-m text-tab unmark cancel-field refocus
confirm confirm-next confirm-m dismiss leave outside done
""".split()


def prepare(out, hold):
    need(type(hold) is int and 0 <= hold <= 8, "Use 0–8 seconds for capture")
    need(not os.path.lexists(out), "Use a new evidence directory")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    root = out / "Lab"
    root.mkdir(mode=0o700)
    (root / "Assets").mkdir()
    for marker in (".mags-disposable", ".mags-music-navigation"):
        (root / marker).touch()
    prefs = str(out / "preferences")
    env = dict(HOME=str(out), APPDATA=prefs, XDG_CONFIG_HOME=prefs, LANG="en_US.UTF-8",
               PATH="/usr/bin:/bin", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_TERMINAL_PROMPT="0", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_CHECK_INPUT="music-navigation", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_MUSIC_HOLD=str(hold))
    return root, env


def verify(trace):
    need(not any(s in trace for s in ("MAGS_RECEIPT", "MAGS_INPUT_GUARD", "MAGS_INPUT_TIMEOUT",
                                      "MAGS_QA_FORBIDDEN", "panicked at", "MAGS_MIX ")),
         "Unexpected dispatch, failure or another replay")
    lines = [line for line in trace.splitlines() if line.startswith("MAGS_MUSIC_KEYS")]
    need(lines and lines.pop() == "MAGS_MUSIC_KEYS_DONE" and len(lines) == len(STEPS)
         and all(line.startswith(PREFIX) for line in lines), "Incomplete or duplicate keyboard replay")
    rows = []
    for i, (stage, line) in enumerate(zip(STEPS, lines)):
        row = json.loads(line.removeprefix(PREFIX))

        def between(first, last):
            return STEPS.index(first) <= i <= STEPS.index(last)

        selected = None
        if between("first", "held-m"):
            selected = "pads"
        if between("next", "ime-next") or between("previous", "done"):
            selected = "melody"
        if between("held-next", "edge"):
            selected = "percussion"
        lanes = {}
        if between("mute", "done"):
            lanes["pads"] = [True, False]
        if between("solo", "done"):
            lanes["melody"] = [False, True]
        editing = between("open-field", "unmark")
        focus = between("focus", "late-escape") or between("refocus", "dismiss")
        pending = between("arm-space", "held-space") or between("rearm", "ime-escape")
        tabs = row.get("tabs")
        need(type(tabs) is int and (1 <= tabs <= 24 if stage in ("focus", "refocus") else tabs == 0),
             f"Unexpected Tab count at {stage}")
        # GPUI can retain the removed text handle until the next traversal.
        # Both focus states are safe only during this one unmounted transition.
        field = row.get("field") if stage == "cancel-field" else editing
        expected = dict(after=stage, layer=selected, lanes=lanes, intensity=55 if stage == "up" else 50,
                        pending=pending, confirm=between("confirm", "confirm-m"), focus=focus,
                        tabs=tabs, editing=editing, field=field, marked=between("compose", "text-tab"),
                        text="音" if between("compose", "done") else "", player=False)
        need(type(field) is bool and json.dumps(expected, sort_keys=True) == json.dumps(row, sort_keys=True),
             f"Music context, selection, mix, text or cancellation differed at {stage}")
        rows.append(row)
    return rows


def run(out, binary, hold):
    binary = binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK), "An executable development desktop is required")
    root, env = prepare(out, hold)
    before = snapshot(root)
    log = root.parent / "input.log"
    with log.open("x") as f, subprocess.Popen([binary], cwd=root.parent, env=env,
                                              stdout=f, stderr=subprocess.STDOUT) as proc:
        try:
            (root.parent / "app.pid").write_text(f"{proc.pid}\n")
            proc.wait(timeout=65)
        finally:
            if proc.poll() is None:
                proc.kill()
    need(proc.returncode == 0 and log.stat().st_size < 4_000_000, "Desktop failed")
    need(snapshot(root) == before, "Music lab project changed")
    rows = verify(log.read_text())
    report = dict(scope="Native GPUI, synthetic pending loads and marked text, silent unlinked layers",
                  audioDevice=False, unity=False, unchanged=len(before), observations=rows)
    with (root.parent / "verified.json").open("x") as result:
        print(json.dumps(report, indent=2), file=result)
    print(f"PASS · {len(rows)} Music observations · Tab, layer selection, mute, solo, intensity, "
          "request cancellation and late-response rejection · no output device")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--preview-seconds", type=int, default=0, choices=range(9))
    args = parser.parse_args()
    run(args.out, args.binary, args.preview_seconds)
