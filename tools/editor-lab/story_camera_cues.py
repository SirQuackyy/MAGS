"""Verify native cue seeking and key alignment in an isolated offline storyboard."""
import argparse
import json
import math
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


# The key moves once, is undone, and remains available to Redo after frame navigation.
FRAMES = [
    ("voice",           None,  None,     None, None, None),
    ("open",            None,  None,     None, None, None),
    ("subframe-back",      1,  .117,     None,    0,    0),
    ("insert",          None,  .100,     None,    0,    0),
    ("draft-next",      None,  .100,     .100,    1,    0),
    ("move",            None,  4/30,     .100,    1,    0),
    ("undo",            None,  4/30,     4/30,    2,    0),
    ("undo-back",       None,  4/30,     .100,    1,    1),
    ("undo-next",       None,  .100,     .100,    1,    1),
    ("frame-preview",   None,  4/30,     .100,    1,    1),
    ("redo-back",       None,  4/30,     .100,    1,    1),
    ("redo",            None,  .100,     .100,    1,    1),
    ("discard",         None,  4/30,     4/30,    2,    0),
    ("finish",          None,  None,     None, None, None),
]
FRAME_HITS = {"subframe-back": False, "draft-next": True, "undo-back": False,
              "undo-next": True, "redo-back": False}


def pair(value):
    return type(value) is list and len(value) == 2 and all(
        type(n) in (int, float) and math.isfinite(n) for n in value)


def frame_target(row, step, cursor):
    badge = {None: None, .117: "F 3+", .1: "F 3", 4/30: "F 4"}[cursor]
    need(row.get("badge") == badge and row.get("windowActive") is True and pair(row.get("viewport")),
         f"Wrong frame counter or inactive window before {step}")
    width, height = row["viewport"]
    need(720 <= width <= 8192 and 500 <= height <= 8192, "Wrong viewport")
    hit = row.get("frameHit")
    if step not in FRAME_HITS:
        need(hit is None, "Unexpected frame click")
        return
    need(type(hit) is dict and set(hit) == {"forward", "xy", "rulerLeft", "cueLeft", "rulerTop"}
         and hit["forward"] is FRAME_HITS[step] and pair(hit["xy"])
         and pair([hit["rulerLeft"], hit["cueLeft"]]) and pair([hit["rulerTop"], 0]),
         f"Wrong frame action before {step}")
    x, y = hit["xy"]
    back, forward = hit["rulerLeft"] - 50, hit["cueLeft"] - 15
    need(10 <= back < forward <= width-10 and 115 <= forward-back <= 155
         and 14 <= y <= height-44 and 17 <= hit["rulerTop"]-y < 38
         and near(x, forward if hit["forward"] else back), f"Clipped or incorrect step at {step}")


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


# Real menu and palette actions join the same commands as the six physical
# bindings. A Held or text-preferred event must leave the state unchanged.
# before                cue   cursor  middle undo  redo     input
SHORTCUTS = [
    ("voice",           None, None,   None,  None, None, "click-voice"),
    ("open",            None, None,   None,  None, None, "click-camera"),
    ("previous",           1, .117,   None,     0,    0, "alt-left"),
    ("first",              0, .117,   None,     0,    0, "alt-left"),
    ("next",               0, .117,   None,     0,    0, "alt-right"),
    ("held-cue",           1, .117,   None,     0,    0, "alt-right"),
    ("ime-cue",            1, .117,   None,     0,    0, "alt-right"),
    ("palette",            1, .117,   None,     0,    0, "ctrl-k"),
    ("field-frame",        1, .117,   None,     0,    0, "shift-right"),
    ("query",              1, .117,   None,     0,    0, "type"),
    ("choose",             1, .117,   None,     0,    0, "enter"),
    ("menu",               2, .117,   None,     0,    0, "menu-previous"),
    ("back",               1, .117,   None,     0,    0, "shift-left"),
    ("held-insert",     None, .100,   None,     0,    0, "k"),
    ("insert",          None, .100,   None,     0,    0, "k"),
    ("occupied",        None, .100,   .100,     1,    0, "k"),
    ("stationary",      None, .100,   .100,     1,    0, "shift-k"),
    ("forward",         None, .100,   .100,     1,    0, "shift-right"),
    ("move",            None, 4/30,   .100,     1,    0, "shift-k"),
    ("undo",            None, 4/30,   4/30,     2,    0, "ctrl-z"),
    ("animation",       None, 4/30,   .100,     1,    1, "alt-right"),
    ("signal",             3, .900,   .100,     1,    1, "alt-left"),
    ("capture",            2, .117,   .100,     1,    1, "observe"),
    ("redo",               2, .117,   .100,     1,    1, "ctrl-shift-z"),
    ("discard",         None, 4/30,   4/30,     2,    0, "escape"),
    ("finish",          None, None,   None,  None, None, "observe"),
]


def verify(trace, frames=False, shortcuts=False):
    need(not (frames and shortcuts), "Choose one replay mode")
    steps = [r[:6] for r in SHORTCUTS] if shortcuts else FRAMES if frames else STEPS
    need(len(trace) == len(steps), "Incomplete cue replay")
    for i, (row, (step, index, cursor, middle, undo, redo)) in enumerate(zip(trace, steps)):
        active = cursor is not None
        expected = dict(before=step, scene=True, playing=False, palette=False, busy=False, waveforms=1,
                        active=active, shot=int(step != "voice"), stale=False, notice=None,
                        source=None if step == "voice" else ["Audio", 2.517],
                        count=7 if active else None, cursor=cursor, undo=undo, redo=redo,
                        selected=int(middle is not None) if active else None,
                        dirty=(middle is not None) if active else None,
                        cue=None if index is None else [index, *CUES[index]])
        if shortcuts:
            field = step in ("field-frame", "query", "choose")
            need(type(row) is dict and type(row.get("root")) is bool, f"Missing focus before {step}")
            expected.update(input=SHORTCUTS[i][6], palette=field, field=field, windowActive=True,
                            root=row["root"] if i < 2 else not field,
                            held=step.startswith("held-"), preferText=step == "ime-cue",
                            paletteKeys="Option+→" if step == "choose" else None,
                            menu="Previous cue in camera shot    Option+←" if step == "menu" else None)
        extra = {"frameHit", "viewport", "windowActive", "badge"} if frames else set()
        need(type(row) is dict and set(row) == set(expected) | {"keys", "planKeys"} | extra,
             f"Incomplete camera state before {step}")
        if frames:
            frame_target(row, step, cursor)
        for key, value in expected.items():
            need(same(row[key], value), f"Wrong {key} before {step}")
        if active:
            positions(row["keys"], [0, 5] if middle is None else [0, middle, 5], step)
        else:
            need(row["keys"] is None, f"Unexpected draft before {step}")
        # Explicit keys add the blend pre-roll hold. The preset has only two.
        projected = (.533 if middle == 4/30 else .5 if middle == .1 else None) if frames or shortcuts else None
        positions(row["planKeys"], [0, 5.4] if middle is None else [0, .4, projected or middle + .4, 5.4], step)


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
    frames = getattr(args, "frames", False)
    shortcuts = getattr(args, "shortcuts", False)
    need(not (shortcuts and frames), "Choose one replay mode")
    if shortcuts:
        (root/".mags-camera-shortcuts").touch(exist_ok=False)
        env["MAGS_CAMERA_CUES"] = "shortcuts"
    if frames:
        (root/".mags-camera-frames").touch(exist_ok=False)
        env["MAGS_CAMERA_FRAME_CHECK"] = "1"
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
    verify(trace, frames, shortcuts)
    need(not any(p.is_symlink() for p in root.rglob("*")) and snapshot(root) == before
         and saved == revision(script) and originals == [revision(p) for p in inputs], "Unexpected project write")
    report = dict(scope="native disconnected GPUI", observations=len(trace), shot="beacon",
                  observedSaves=0, sourcesUnchanged=True, historyVerified=True)
    if shortcuts:
        report.update(cameraCommands=6, menu=True, palette=True, heldGuard=True, textGuard=True,
                      redoAfterSeek=True, cameraKeySeconds=4/30, projectedClipSeconds=.533,
                      captureStep="capture")
    elif frames:
        report.update(frameClicks=len(FRAME_HITS), shotFrames=[3, 4], redoAfterSeek=True,
                      cameraKeySeconds=4/30, projectedClipSeconds=.533, captureStep="frame-preview")
    else:
        report.update(trigger="Lamp.Dim", timelineSeconds=4.8, shotSeconds=2.4, clipSeconds=2.8)
    with (out/"result.json").open("x") as f:
        print(json.dumps(report, indent=2), file=f)
    print(f"Passed {len(trace)} disconnected camera cue observations and verified discard")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--hold-seconds", type=int, default=3)
    mode = cli.add_mutually_exclusive_group()
    mode.add_argument("--shortcuts", action="store_true", help="Exercise six camera shortcuts, menu and palette")
    mode.add_argument("--frames", action="store_true", help="Step the camera playhead around an undone key move")
    run(cli.parse_args())
