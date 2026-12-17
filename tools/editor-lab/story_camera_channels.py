"""Exercise camera channel comparison in a disconnected GPUI with simulated Unity replies."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time

from review_inputs import need
from story_camera import near, revision
from story_scrub import prepare, snapshot


PREFIX = "MAGS_CAMERA_CHANNELS"
CHANGED = "Unity changed. Choose Back, then Read Unity XYZ to compare again."
BASE = [(0., [0., 2., 10.]), (1.2, [2., 6., 7.]), (2.4, [4., 2., 5.])]
RAW = [(0., [5., 2., 10.]), (1.5, [2., -2., 7.]), (2.4, [4., 2., 12.])]
STALE = [(0., [9., 2., 10.]), *RAW[1:]]
KEY_RAW = [*RAW[:2], (2.4, [4., 4., 12.])]
KEY_STALE = [*RAW[:2], (2.4, [4., 6., 12.])]
ALL = "XYZTC"
SEED = '''id = "approach"
camera_interpolation = "linear"
camera_keys = [
    { t = 0.0, offset = [0.0, 2.0, 10.0] },
    { t = 1.2, offset = [2.0, 6.0, 7.0] },
    { t = 2.4, offset = [4.0, 2.0, 5.0] },
]'''

# State BEFORE each input. T is timing, C is curve. The final column checks
# whether the preceding callback token has already been invalidated.
STEPS = [
    ("open", None, None, False),
    ("seed", None, None, False),
    ("omit-x", ALL, 0, True),
    ("obsolete", "YZTC", 1, True),
    ("omit-y", "YZTC", 1, False),
    ("omit-z", "ZTC", 1, True),
    ("curve-only", "TC", 1, True),
    ("none-disabled", "C", 0, True),
    ("all", "C", 0, False),
    ("all-disabled", ALL, 0, True),
    ("keep-script-curve", ALL, 0, False),
    ("keep-script-time", "XYZT", 0, True),
    ("keep-script-x", "XYZ", 0, True),
    ("partial-preview", "YZ", 1, True),
    ("next", "YZ", 1, False),
    ("mismatch", "YZ", 2, True),
    ("blocked", "YZ", 2, True),
    ("back", "YZ", 2, False),
    ("discard", None, None, True),
    ("finish", None, None, True),
]


# Same film, with a second Y edit for the last key. A skipped key must
# remain in the comparison pager while its original pose stays on the graph.
# The final column contains zero-based indices excluded from the draft.
KEY_STEPS = [
    ("open", None, None, False, ()),
    ("seed", None, None, False, ()),
    ("omit-curve", ALL, 0, True, ()),
    ("skip-key", "XYZT", 0, True, ()),
    ("obsolete-key", "XYZT", 0, True, (0,)),
    ("next-key", "XYZT", 0, False, (0,)),
    ("only-key", "XYZT", 1, True, (0,)),
    ("last-key", "XYZT", 1, True, (0, 2)),
    ("omit-time", "XYZT", 1, False, (0, 2)),
    ("key-preview", "XYZ", 1, True, (0, 2)),
    ("next", "XYZ", 1, False, (0, 2)),
    ("include-again", "XYZ", 2, True, (0, 2)),
    ("all-keys", "XYZ", 2, True, (0,)),
    ("all-keys-disabled", "XYZ", 2, True, ()),
    ("prev-key", "XYZ", 2, False, ()),
    ("keep-middle", "XYZ", 1, True, ()),
    ("mismatch", "XYZ", 1, True, (0, 2)),
    ("blocked", "XYZ", 1, True, (0, 2)),
    ("back", "XYZ", 1, False, (0, 2)),
    ("discard", None, None, True, ()),
    ("finish", None, None, True, ()),
]


def keys(values):
    return [dict(t=t, offset=offset) for t, offset in values]


def same(value, expected):
    if type(expected) is float:
        return near(value, expected)
    if type(value) is not type(expected):
        return False
    if isinstance(expected, dict):
        return value.keys() == expected.keys() and all(same(value[k], x) for k, x in expected.items())
    if isinstance(expected, list):
        return len(value) == len(expected) and all(map(same, value, expected))
    return value == expected


def preview(mask, selected, raw=RAW, omitted=()):
    mixed = [(b if "T" in mask else a,
              [y if k in mask else x for k, x, y in zip("XYZ", pos, incoming)])
             for (a, pos), (b, incoming) in zip(BASE, raw)]
    changes = [i for i, (before, after) in enumerate(zip(BASE, mixed)) if before != after]
    for i in omitted:
        mixed[i] = BASE[i]
    fraction = 0. if "C" in mask else .6 / mixed[1][0]
    return dict(keys=keys(mixed), clip=keys(mixed), curve="hold" if "C" in mask else "linear",
                raw=keys(raw), partial=mask != ALL or bool(omitted), changes=changes,
                at=changes.index(selected) if changes else 0, selected=selected, cursor=mixed[selected][0],
                sample=[a + fraction * (b-a) for a, b in zip(mixed[0][1], mixed[1][1])])


def verify(trace, key_filter=False):
    steps = KEY_STEPS if key_filter else [(*step, ()) for step in STEPS]
    raw, stale = (KEY_RAW, KEY_STALE) if key_filter else (RAW, STALE)
    need(len(trace) == len(steps), "Incomplete channel trace")
    for row, (step, mask, selected, replaced, omitted) in zip(trace, steps):
        expected = dict(before=step, scene=True, shot="approach", plan=keys(BASE), replaced=replaced,
                        notice=CHANGED if step in ("blocked", "back") else None,
                        draft=None if step in ("open", "finish") else keys(BASE),
                        reply={"seed": keys(raw), "mismatch": keys(stale)}.get(step),
                        preview=preview(mask, selected, raw, omitted) if mask else None)
        need(type(row) is dict and row.keys() == expected.keys(), f"Incomplete state before {step}")
        for name, value in expected.items():
            need(same(row[name], value), f"Incorrect {name} before {step}")


def parse(log):
    need(log.is_file() and not log.is_symlink() and log.stat().st_size <= 8_000_000, "Invalid input log")
    lines = [line for line in log.read_text().splitlines() if line.startswith(PREFIX)]
    need(lines and lines[-1] == PREFIX + "_DONE" and all(line.startswith(PREFIX + " ") for line in lines[:-1]),
         "Aborted or missing completion")
    return [json.loads(line.removeprefix(PREFIX + " ")) for line in lines[:-1]]


def run(args):
    need(1 <= args.hold_seconds <= 15, "Use a 1–15 second capture hold")
    need(not os.path.lexists(args.output), "Choose a fresh output directory")
    inputs = (args.approach, args.beacon, Path(__file__).parent / "storyboard/pier-lights.toml")
    need(all(p.is_file() and not p.is_symlink() and p.stat().st_size <= 16*1024*1024 for p in inputs),
         "Use local fixture images and source")
    originals = [revision(p) for p in inputs]
    binary, out, root, script, env = prepare(args)
    source = script.read_text()
    need(source.count('id = "approach"') == 1 and "camera_keys" not in source
         and "camera_interpolation" not in source, "Unexpected fixture script")
    script.write_text(source.replace('id = "approach"', SEED))
    for marker in (".mags-trim-test", ".mags-camera-channels"):
        (root/marker).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CHECK_DRAW="1", MAGS_CAMERA_CUES="channels",
               MAGS_CAMERA_PREVIEW_SECONDS=str(args.hold_seconds))
    if args.keys:
        env["MAGS_CAMERA_KEY_FILTER"] = "1"
    before, saved = snapshot(root), revision(script)
    log = out/"input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            (out/"app.pid").write_text(f"{app.pid}\n")
            deadline = time.monotonic() + 50
            while app.poll() is None:
                need(time.monotonic() < deadline, "Camera channel replay timed out")
                need(revision(script) == saved, "Preview changed the script")
                time.sleep(.075)
            need(app.returncode == 0, "Camera channel lab exited abnormally")
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=4)
    trace = parse(log)
    verify(trace, args.keys)
    need(not any(p.is_symlink() for p in root.rglob("*")) and snapshot(root) == before
         and saved == revision(script) and originals == [revision(p) for p in inputs], "Unexpected project write")
    report = dict(scope="native disconnected GPUI, simulated Unity replies and delayed callback",
                  observations=len(trace), shot="approach", observedSaves=0, sourcesUnchanged=True)
    if args.keys:
        report.update(captureStep="key-preview", includedKeys=[2], retainedKeys=[1, 3],
                      retained=["Timing", "Curve"], staleExcludedKeyRejected=True)
    else:
        report.update(captureStep="partial-preview", included=["Y", "Z"], retained=["X", "Timing", "Curve"],
                      staleExcludedAxisRejected=True)
    with (out/"result.json").open("x") as f:
        print(json.dumps(report, indent=2), file=f)
    print(f"Passed {len(trace)} disconnected camera channel observations using simulated Unity replies")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--keys", action="store_true", help="Exercise individual camera key selection")
    cli.add_argument("--hold-seconds", type=int, default=3)
    run(cli.parse_args())
