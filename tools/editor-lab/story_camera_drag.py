"""Exercise held XYZ graph gestures in a disconnected GPUI lab and discard the local draft."""
import argparse
import json
import math
import mmap
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need
from story_camera import BASE, INSERT, check_keys, near, revision
from story_scrub import prepare, snapshot


MOVED = (1.5, BASE)
LIFTED = (1.5, [0, 2.7, 10])
NEIGHBOR = "Keep at least 1 ms between adjacent keys."
# Observations precede each named action. A candidate may be painted on the
# graph, but the planned and editable keys must stay unchanged until release.
# step                  undo  redo  middle  pointer down   painted middle
STEPS = [
    ("open",            None, None, None,   False, None),
    ("seek",               0, 0,    None,   False, None),
    ("insert",             0, 0,    None,   False, None),
    ("time-down",          1, 0,    INSERT, False, None),
    ("time-first",         1, 0,    INSERT, True,  None),
    ("time-second",        1, 0,    INSERT, True,  (1.3, BASE)),
    ("time-up",            1, 0,    INSERT, True,  MOVED),
    ("undo-time",          2, 0,    MOVED,  False, None),
    ("collision-down",     1, 1,    INSERT, False, None),
    ("collision",          1, 1,    INSERT, True,  None),
    ("reject",             1, 1,    INSERT, True,  None),
    ("value-down",         1, 1,    INSERT, False, None),
    ("value",              1, 1,    INSERT, True,  None),
    ("escape",             1, 1,    INSERT, True,  (1.2, [0, 2.7, 10])),
    ("after-escape",       1, 1,    INSERT, False, None),
    ("redo-time",          1, 1,    INSERT, False, None),
    ("outside-down",       2, 0,    MOVED,  False, None),
    ("outside-move",       2, 0,    MOVED,  True,  None),
    ("outside-up",         2, 0,    MOVED,  True,  INSERT),
    ("height-down",        2, 0,    MOVED,  False, None),
    ("height-first",       2, 0,    MOVED,  True,  None),
    ("height-second",      2, 0,    MOVED,  True,  (1.5, [0, 2.6, 10])),
    ("height-preview",     2, 0,    MOVED,  True,  LIFTED),
    ("height-up",          2, 0,    MOVED,  True,  LIFTED),
    ("undo-height",        3, 0,    LIFTED, False, None),
    ("redo-height",        2, 1,    MOVED,  False, None),
    ("discard",            3, 0,    LIFTED, False, None),
    ("finish",          None, None, None,   False, None),
]
MOVES = {
    "time-first": (1/24, 0), "time-second": (1/8, 3), "collision": (.5, 0),
    "value": (0, -16), "outside-move": (-1/8, 0),
    "height-first": (0, -8), "height-second": (0, -16),
}
RELEASES = {"time-up", "reject", "after-escape", "outside-up", "height-up"}


def vector(v, count):
    return isinstance(v, list) and len(v) == count and all(
        type(x) in (float, int) and math.isfinite(x) for x in v)


def verify(rows):
    need(len(rows) == len(STEPS), "Incomplete or repeated drag replay")
    pressed = None
    for row, (step, undo, redo, middle, held, preview) in zip(rows, STEPS):
        need(row["before"] == step and row["scene"] is True, f"Scene or step changed at {step}")
        need(row["held"] is held and row["blocked"] is (step == "reject")
             and row["painted"] is (preview is not None), f"Wrong graph preview at {step}")
        need(row["notice"] == (NEIGHBOR if step == "value-down" else None), f"Wrong guard at {step}")
        for field, value in (("undo", undo), ("redo", redo)):
            need(type(row[field]) is type(value) and row[field] == value, f"Wrong {field} at {step}")
        check_keys(row["plan"], middle, step, planned=True)
        if preview is None:
            need(row["preview"] is None and row["previewPlan"] is None, f"Stray preview at {step}")
        else:
            check_keys(row["preview"], preview, step)
            check_keys(row["previewPlan"], preview, step, planned=True)
        need(vector(row["viewport"], 2), f"Missing viewport at {step}")
        width, height = row["viewport"]
        need(720 <= width <= 8192 and 500 <= height <= 8192, f"Bad viewport at {step}")
        if undo is None:
            need(all(row[k] is None for k in ("selected", "cursor", "keys", "rect")), f"Open draft at {step}")
        else:
            check_keys(row["keys"], middle, step)
            cursor = middle[0] if middle else (1.2 if step == "insert" else 0)
            need(near(row["cursor"], cursor) and type(row["selected"]) is int
                 and row["selected"] == int(middle is not None), f"Selection changed at {step}")
            need(vector(row["rect"], 4), f"No graph at {step}")
            left, top, right, bottom = row["rect"]
            need(0 <= left <= right-160 and right <= width and 0 <= top <= height-128
                 and abs(bottom-top-128) < .05, f"Invalid graph bounds at {step}")
        pos = row["position"]
        if step.endswith("-down"):
            need(pressed is None, "Overlapping button holds")
            span = right-left-12
            x = left+6 + middle[0]/2.4*span
            y = top + (74 if step in ("height-down", "value-down") else 38)
            pressed = (x, y, span)
            expected = (x, y)
        elif step in MOVES:
            x, y, span = pressed
            frac, dy = MOVES[step]
            latest = expected = (x + frac*span, y+dy)
        elif step in RELEASES:
            need(pressed is not None, "Unpaired release")
            expected = (latest[0], top-4) if step == "outside-up" else latest
            pressed = None
        elif step == "seek":
            expected = ((left+right)/2, top+8)
        elif step in ("open", "insert"):
            expected = None  # Button bounds vary. The next draft must prove the action.
        else:
            need(pos is None, f"Unexpected pointer input at {step}")
            continue
        need(vector(pos, 2) and 8 <= pos[0] <= width-8 and 12 <= pos[1] <= height-40,
             f"Offscreen pointer input at {step}")
        if expected:
            need(all(abs(a-b) < .05 for a, b in zip(pos, expected)), f"Wrong pointer target at {step}")
    need(pressed is None, "Pointer left held")


def parse(log):
    prefix = "MAGS_KEY_DRAG"
    lines = [line for line in log.read_text(errors="replace").splitlines() if line.startswith(prefix)]
    need(lines and lines[-1] == prefix+"_DONE"
         and all(line.startswith(prefix+" ") for line in lines[:-1]), "Aborted or malformed drag replay")
    return [json.loads(line[len(prefix)+1:]) for line in lines[:-1]]


def run(args):
    need(1 <= args.hold_seconds <= 12, "Use a 1–12 second capture hold")
    need(not os.path.lexists(args.output), "Choose a fresh output directory")
    inputs = (args.approach, args.beacon, Path(__file__).parent/"storyboard/pier-lights.toml")
    need(all(p.is_file() and not p.is_symlink() and p.stat().st_size <= 16*1024*1024 for p in inputs),
         "Use local fixture images and source")
    originals = [revision(p) for p in inputs]
    with args.binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(all(image.find(marker) >= 0 for marker in
                 (b"MAGS_KEY_DRAG_DONE", b".mags-camera-drag", b"MAGS_KEY_DRAG_ABORT")),
             "Use a development build with the dedicated drag replay")
    binary, out, root, script, env = prepare(args)
    for marker in (".mags-trim-test", ".mags-camera-test", ".mags-camera-drag"):
        (root/marker).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CHECK_DRAW="1", MAGS_CAMERA_CUES="drag",
               MAGS_CAMERA_PREVIEW_SECONDS=str(args.hold_seconds))
    before, saved = snapshot(root), revision(script)
    log = out/"input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            (out/"app.pid").write_text(f"{app.pid}\n")
            deadline = time.monotonic()+50
            while app.poll() is None:
                need(time.monotonic() < deadline, "Camera drag replay timed out")
                need(revision(script) == saved, "An unsaved gesture changed the script")
                time.sleep(.075)
            need(app.returncode == 0, "Camera drag lab exited abnormally")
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
    report = dict(scope="native disconnected GPUI", observations=len(trace), shot="approach",
                  observedSaves=0, sourcesUnchanged=True, retimedFrame=45, liftedY=2.7,
                  cancellations=["collision", "escape", "outside"], previewPaints=sum(r["painted"] for r in trace),
                  historyVerified=True, captureStep="height-preview")
    with (out/"result.json").open("x") as f:
        print(json.dumps(report, indent=2), file=f)
    print(f"Passed {len(trace)} disconnected camera drag observations and verified discard")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--hold-seconds", type=int, default=4)
    run(cli.parse_args())
