"""Review Auto easing and key intervals with local GPUI input, no script or Editor writes."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need
from story_camera import near, revision
from story_scrub import prepare, snapshot


PREFIX = "MAGS_CAMERA_EASE"
SEED = '''id = "approach"
camera_keys = [
    { t = 0.0, offset = [0.0, 2.0, 10.0] },
    { t = 2.4, offset = [8.0, -2.0, 2.0] },
]'''
# The pose is a hand-calculated reference for each step. A quarter of the
# time is 5/32 of the distance on Auto, 1/4 on Linear and 0 on Hold.
A = [0., 2., 10.]
B = [8., -2., 2.]
QUARTER = [1.25, 1.375, 8.75]
MID = [4., 0., 6.]
LATE = [6.75, -1.375, 3.25]
BETWEEN = [4.625, -.3125, 5.375]
# before, input, cursor, pose, selected, undo, redo, curve, extra key
STEPS = [
    ("open", 8, None, None, None, None, None, "auto", False),
    ("quarter", 1, 0., A, 0, 0, 0, "auto", False),
    ("ease-preview", None, .6, QUARTER, 0, 0, 0, "auto", False),
    ("linear", 29, .6, QUARTER, 0, 0, 0, "auto", False),
    ("hold", 30, .6, [2., 1., 8.], 0, 1, 0, "linear", False),
    ("auto", 28, .6, A, 0, 2, 0, "hold", False),
    ("middle", 2, .6, QUARTER, 0, 3, 0, "auto", False),
    ("late", 7, 1.2, MID, 0, 3, 0, "auto", False),
    ("return", 1, 1.8, LATE, 0, 3, 0, "auto", False),
    ("insert", 9, .6, QUARTER, 0, 3, 0, "auto", False),
    ("nearby", 2, .6, QUARTER, 1, 4, 0, "auto", True),
    ("undo", "ctrl-z", 1.5, BETWEEN, 1, 4, 0, "auto", True),
    ("probe-redo", 7, .6, QUARTER, 0, 3, 1, "auto", False),
    ("redo", "ctrl-shift-z", 1.8, LATE, 0, 3, 1, "auto", False),
    ("last", "down", 1.5, BETWEEN, 1, 4, 0, "auto", True),
    ("look-back", 2, 2.4, B, 2, 4, 0, "auto", True),
    ("discard", "escape", 1.5, BETWEEN, 2, 4, 0, "auto", True),
    ("finish", None, None, None, None, None, None, "auto", False),
]


def expected(spec):
    step, action, cursor, pose, selected, undo, redo, mode, inserted = spec
    active = selected is not None
    keys = [dict(t=0., offset=A), dict(t=2.4, offset=B)]
    if inserted:
        keys.insert(1, dict(t=.6, offset=QUARTER))
    draft = None
    if active:
        draft = dict(cursor=cursor, sample=pose, selected=selected, undo=undo, redo=redo,
                     dirty=mode != "auto" or inserted, eased=mode == "auto" and not inserted,
                     keys=keys, curve=mode, pair=int(inserted))
    return dict(before=step, action=action, scene=True, shot="approach", active=active,
                draft=draft, keys=keys, curve=mode, windowActive=True)


def same(value, want):
    if type(want) is float:
        return near(value, want)
    if type(value) is not type(want):
        return False
    if isinstance(want, dict):
        return value.keys() == want.keys() and all(same(value[k], v) for k, v in want.items())
    if isinstance(want, list):
        return len(value) == len(want) and all(map(same, value, want))
    return value == want


def verify(trace):
    need(len(trace) == len(STEPS), "Incomplete or repeated easing trace")
    hits = {}
    for actual, spec in zip(trace, STEPS):
        step, action, *_ = spec
        row = actual.copy()
        xy, vp = row.pop("xy", None), row.pop("viewport", None)
        need(same(row, expected(spec)), f"Unexpected easing state before {step}")
        need(type(vp) is list and len(vp) == 2 and
             all(type(v) in (int, float) and math.isfinite(v) and 200 < v < 32768 for v in vp),
             f"Missing viewport before {step}")
        if type(action) is int:
            need(type(xy) is list and len(xy) == 2 and
                 all(type(v) in (int, float) and math.isfinite(v) for v in xy) and
                 10 < xy[0] < vp[0]-10 and 10 < xy[1] < vp[1]-35, f"Missed click before {step}")
            hits[step] = xy
        else:
            need(xy is None, f"Unexpected click before {step}")
    # Compare adjacent controls on the same two-key graph, allowing for
    # small changes in the measured axis label widths between observations.
    need(hits["quarter"][0] + 7 < hits["middle"][0] < hits["late"][0] - 7,
         "Expected three distinct interval controls")


def parse(log):
    lines = [line for line in log.read_text().splitlines() if line.startswith(PREFIX)]
    need(lines and lines[-1] == PREFIX + "_DONE" and all(line.startswith(PREFIX+" ") for line in lines[:-1]),
         "Unexpected completion or interruption")
    return [json.loads(line.removeprefix(PREFIX+" ")) for line in lines[:-1]]


def run(args):
    need(1 <= args.hold_seconds <= 15 and not os.path.lexists(args.output), "Use a fresh output folder and 1–15 second hold")
    inputs = (args.approach, args.beacon, Path(__file__).parent/"storyboard/pier-lights.toml")
    need(all(f.is_file() and not f.is_symlink() and f.stat().st_size <= 16*1024*1024 for f in inputs),
         "Use the local fixture images and script")
    originals = [revision(f) for f in inputs]
    binary, out, root, script, env = prepare(args)
    body = script.read_text()
    need(body.count('id = "approach"') == 1 and "camera_keys" not in body and "camera_interpolation" not in body,
         "Unexpected fixture shot")
    script.write_text(body.replace('id = "approach"', SEED))
    for name in (".mags-trim-test", ".mags-camera-ease"):
        (root/name).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CAMERA_CUES="easing",
               MAGS_CHECK_DRAW="1", MAGS_CAMERA_PREVIEW_SECONDS=str(args.hold_seconds))
    log = out/"input.log"
    before, saved = snapshot(root), revision(script)
    with log.open("x") as stream:
        app = subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            (out/"app.pid").write_text(f"{app.pid}\n")
            deadline = time.monotonic() + 55
            while app.poll() is None:
                need(time.monotonic() < deadline, "Easing replay timed out")
                need(revision(script) == saved, "Script was changed or replaced during preview")
                time.sleep(.075)
            need(app.returncode == 0, "Desktop exited abnormally")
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
    need(not any(f.is_symlink() for f in root.rglob("*")) and snapshot(root) == before and
         saved == revision(script) and originals == [revision(f) for f in inputs], "Unexpected source changes")
    report = dict(scope="Disconnected GPUI, local camera curve and draft only", observations=len(trace),
                  clicks=sum(type(s[1]) is int for s in STEPS), captureStep="ease-preview",
                  firstQuarter=QUARTER, selectedModes=["auto", "linear", "hold"],
                  undoAndRedo=True, observedSaves=0, sourcesUnchanged=True,
                  scriptSha256=hashlib.sha256(saved[1]).hexdigest(), inputSha256=hashlib.sha256(log.read_bytes()).hexdigest())
    with (out/"result.json").open("x") as stream:
        print(json.dumps(report, indent=2), file=stream)
    print(f"Passed {len(trace)} local camera interval observations with no script writes")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--hold-seconds", type=int, default=4)
    run(cli.parse_args())
