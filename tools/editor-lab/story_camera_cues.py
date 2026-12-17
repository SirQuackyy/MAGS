"""Verify native cue seeking and key alignment in an isolated offline storyboard."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need
from story_camera import near, revision
from story_scrub import prepare, snapshot


# Exact Timeline events in the installed Beacon shot, including the absent voice.
CUES = [
    ["Dialogue", "Line.beacon_lit", 2.517],
    ["Audio", "beacon_lit", 2.517],
    ["Signals", "Light", 2.517],
    ["Animation", "Lamp", 3.3],
    ["Signals", "Trigger · Dim · Lamp", 4.8],
    ["Dialogue", "Line.second_bell", 5.4],
    ["Audio", "second_bell", 5.4],
]
# State immediately before the input. Middle key is in shot-local seconds.
# step                  cue    cursor   middle  undo  redo
STEPS = [
    ("voice",           None,  None,    None, None, None),
    ("open",            None,  None,    None, None, None),
    ("signal",             1,  .117,    None,    0,    0),
    ("tick-dialogue",      2,  .117,    None,    0,    0),
    ("prev-disabled",      0,  .117,    None,    0,    0),
    ("tick-voice",         0,  .117,    None,    0,    0),
    ("frame-grid",         1,  .117,    None,    0,    0),
    ("previous",        None,  4/30,    None,    0,    0),
    ("animation",          2,  .117,    None,    0,    0),
    ("trigger",            3,  .900,    None,    0,    0),
    ("trigger-preview",    4,  2.4,     None,    0,    0),
    ("insert",             4,  2.4,     None,    0,    0),
    ("occupied",           4,  2.4,      2.4,    1,    0),
    ("dialogue",           4,  2.4,      2.4,    1,    0),
    ("missing-audio",      5,  3.0,      2.4,    1,    0),
    ("next-disabled",      6,  3.0,      2.4,    1,    0),
    ("back",               6,  3.0,      2.4,    1,    0),
    ("move",               5,  3.0,      2.4,    1,    0),
    ("undo",               5,  3.0,      3.0,    2,    0),
    ("redo",               5,  3.0,      2.4,    1,    1),
    ("discard",            5,  3.0,      3.0,    2,    0),
    ("finish",          None,  None,    None, None, None),
]


def same(actual, expected):
    if type(expected) is float:
        return near(actual, expected)
    if type(actual) is not type(expected):
        return False
    if isinstance(expected, list):
        return len(actual) == len(expected) and all(map(same, actual, expected))
    return actual == expected


def positions(actual, times, step):
    need(type(actual) is list and len(actual) == len(times), f"Wrong key count before {step}")
    for k, t in zip(actual, times):
        need(type(k) is dict and set(k) == {"offset", "t"} and near(k["t"], t)
             and same(k["offset"], [0., 1.6, 1.4]), f"Wrong close-up position or clock before {step}")


def verify(trace):
    need(len(trace) == len(STEPS), "Incomplete cue replay")
    for row, (step, index, cursor, middle, undo, redo) in zip(trace, STEPS):
        active = cursor is not None
        expected = dict(before=step, scene=True, playing=False, palette=False, busy=False, waveforms=1,
                        active=active, shot=int(step != "voice"), stale=False, notice=None,
                        source=None if step == "voice" else ["Audio", 2.517],
                        count=7 if active else None, cursor=cursor, undo=undo, redo=redo,
                        selected=int(middle is not None) if active else None,
                        dirty=(middle is not None) if active else None,
                        cue=None if index is None else [index, *CUES[index]])
        need(type(row) is dict and set(row) == set(expected) | {"keys", "planKeys"},
             f"Incomplete camera state before {step}")
        for key, value in expected.items():
            need(same(row[key], value), f"Wrong {key} before {step}")
        if active:
            positions(row["keys"], [0, 5] if middle is None else [0, middle, 5], step)
        else:
            need(row["keys"] is None, f"Unexpected draft before {step}")
        # Explicit keys add the blend pre-roll hold. The preset has only two.
        positions(row["planKeys"], [0, 5.4] if middle is None else [0, .4, middle + .4, 5.4], step)


def parse(log):
    need(log.is_file() and not log.is_symlink() and log.stat().st_size <= 8_000_000, "Invalid cue log")
    prefix = "MAGS_CAMERA_CUES"
    lines = [line for line in log.read_text().splitlines() if line.startswith(prefix)]
    need(lines and lines[-1] == prefix + "_DONE" and all(line.startswith(prefix + " ") for line in lines[:-1]),
         "Missing completion or aborted cue input")
    return [json.loads(line.removeprefix(prefix + " ")) for line in lines[:-1]]


def run(args):
    need(1 <= args.hold_seconds <= 15, "Use a 1–15 second capture hold")
    need(not os.path.lexists(args.output), "Choose a fresh output directory")
    inputs = (args.approach, args.beacon, Path(__file__).parent / "storyboard/pier-lights.toml")
    need(all(p.is_file() and not p.is_symlink() and p.stat().st_size <= 16*1024*1024 for p in inputs),
         "Use local fixture images and source")
    originals = [revision(p) for p in inputs]
    binary, out, root, script, env = prepare(args)
    for marker in (".mags-trim-test", ".mags-camera-test", ".mags-camera-cues"):
        (root/marker).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CHECK_DRAW="1", MAGS_CAMERA_CUES="1",
               MAGS_CAMERA_PREVIEW_SECONDS=str(args.hold_seconds))
    before, saved = snapshot(root), revision(script)
    log = out/"input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            (out/"app.pid").write_text(f"{app.pid}\n")
            deadline = time.monotonic() + 50
            while app.poll() is None:
                need(time.monotonic() < deadline, "Camera cue replay timed out")
                need(revision(script) == saved, "An unsaved operation changed the script")
                time.sleep(.075)
            need(app.returncode == 0, "Camera cue lab exited abnormally")
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=4)
    trace = parse(log)
    verify(trace)
    need(not any(p.is_symlink() for p in root.rglob("*")) and snapshot(root) == before
         and saved == revision(script) and originals == [revision(p) for p in inputs], "Unexpected project write")
    report = dict(scope="native disconnected GPUI", observations=len(trace), shot="beacon",
                  trigger="Lamp.Dim", timelineSeconds=4.8, shotSeconds=2.4, clipSeconds=2.8,
                  observedSaves=0, sourcesUnchanged=True, historyVerified=True)
    with (out/"result.json").open("x") as f:
        print(json.dumps(report, indent=2), file=f)
    print(f"Passed {len(trace)} disconnected camera cue observations and verified discard")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--hold-seconds", type=int, default=3)
    run(cli.parse_args())
