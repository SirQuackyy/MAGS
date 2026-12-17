"""Check exact camera values, text Undo and stale protection in a fresh GPUI lab."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from review_inputs import need
from story_camera import INSERT, check_keys, near, revision
from story_scrub import prepare, snapshot


ORIGINAL = b"Establish the pier and hold on the unlit beacon."
EXTERNAL = b"Establish the pier and hold on the quiet beacon."
SCRIPT = Path("Design/cutscenes/pier-lights.toml")
MARKERS = (".mags-disposable", ".mags-trim-test", ".mags-camera-test", ".mags-camera-exact")
STALE = "Script changed on disk. Cancel to reload before editing."
INVALID = "Keep at least 1 ms between adjacent keys."
EDITED = (1.375, [-3.125, 4.25, 8.75])
STEPS = (
    "open seek insert exact mark ime-enter invalid reject time field-undo field-redo "
    "focus-x x focus-y y focus-z z field-save preview apply undo redo edit-again "
    "replace cancel edit-race change race stale-apply close discard finish"
).split()


def form_states():
    # Receipts precede dispatch. Only one field changes at a time, and text
    # Undo/Redo must not change the draft, its key selection or its history.
    states = {}

    def at(steps, focused, t, x="0", y="2.5", z="10"):
        for step in steps.split():
            states[step] = (focused, [t, x, y, z])

    at("mark", 0, "1.2")
    at("ime-enter invalid", 0, "1")
    at("reject time field-redo", 0, "2.4")
    at("field-undo focus-x", 0, "1.375")
    at("x", 1, "1.375")
    at("focus-y", 1, "1.375", "-3.125")
    at("y", 2, "1.375", "-3.125")
    at("focus-z", 2, "1.375", "-3.125", "4.25")
    at("z", 3, "1.375", "-3.125", "4.25")
    at("field-save preview apply", 3, "1.375", "-3.125", "4.25", "8.75")
    at("replace change", 0, "1.375", "-3.125", "4.25", "8.75")
    at("cancel", 0, "0.875", "-3.125", "4.25", "8.75")
    at("race stale-apply close", 0, "1.625", "-3.125", "4.25", "8.75")
    return states


FORMS = form_states()


def verify(trace):
    steps = [row["before"] for row in trace]
    if steps != STEPS:
        mismatch = next((i for i, (a, b) in enumerate(zip(steps, STEPS)) if a != b),
                        min(len(steps), len(STEPS)))
        expected_step = STEPS[mismatch] if mismatch < len(STEPS) else "end"
        actual_step = steps[mismatch] if mismatch < len(steps) else "end"
        raise ValueError(f"Exact input {mismatch + 1} expected {expected_step}, observed {actual_step}")
    for i, row in enumerate(trace):
        step = STEPS[i]
        active = step not in ("open", "finish")
        custom = active and i >= STEPS.index("exact")
        changed = custom and i >= STEPS.index("undo") and step != "redo"
        middle = EDITED if changed else INSERT if custom else None
        undo = 2 if changed else 1 if custom else 0
        focus, fields = FORMS.get(step, (None, None))
        stale = step in ("close", "discard") or (step == "stale-apply" and row["stale"] is True)
        invalid = step in ("reject", "time", "field-redo")
        marked = step in ("ime-enter", "invalid")
        expected = {
            "scene": True, "busy": False, "palette": False, "active": active,
            "stale": stale if active else None, "dirty": custom if active else None,
            "custom": custom if active else None, "selected": int(custom) if active else None,
            "undo": undo if active else None, "redo": int(step == "redo") if active else None,
            "fields": fields, "focus": focus, "marked": marked,
            "applyEnabled": None if fields is None else not (marked or stale or invalid),
            "error": INVALID if invalid else STALE if stale and fields is not None else None,
            "notice": STALE if stale else None,
        }
        for key, value in expected.items():
            need(key in row and type(row[key]) is type(value) and row[key] == value,
                 f"Wrong {key} before {step}")
        if active:
            cursor = middle[0] if middle else 1.2 if step == "insert" else 0
            need(near(row["cursor"], cursor) and near(row["duration"], 2.4), f"Ruler before {step}")
            check_keys(row["keys"], middle, f"draft before {step}")
        else:
            need(all(row[k] is None for k in ("cursor", "duration", "keys")), f"Open draft before {step}")
        check_keys(row["planKeys"], middle, f"plan before {step}", planned=True)
        if changed:
            # These four numbers are exactly representable binary fractions.
            for source in ("keys", "planKeys"):
                need(row[source][1] == {"t": EDITED[0], "offset": EDITED[1]},
                     f"Lost exact numeric input in {source} before {step}")


def rows(log, *, final=False):
    trace = []
    for line in log.read_bytes().splitlines(keepends=True):
        if not final and not line.endswith(b"\n"):
            continue
        if line.startswith(b"MAGS_EXACT_ABORT "):
            failure = json.loads(line.removeprefix(b"MAGS_EXACT_ABORT "))
            raise ValueError(f"Camera replay stopped at {failure['before']}: {failure['reason']}")
        if line.startswith(b"MAGS_EXACT "):
            trace.append(json.loads(line.removeprefix(b"MAGS_EXACT ")))
    return trace


def replace_external(root, script, expected):
    """Replace one description in the disposable script, keeping size and mtime."""
    need(root.resolve() == root and not (root / "ProjectSettings").exists() and not (root / ".git").exists()
         and script == root / SCRIPT and script.resolve() == script
         and all((root / marker).is_file() and not (root / marker).is_symlink() for marker in MARKERS),
         "Expected a marked, unlinked exact camera lab")
    need(revision(script) == expected and expected[1].count(ORIGINAL) == 1,
         "Camera source changed before the external edit")
    before = script.stat()
    need(before.st_nlink == 1, "Refusing to replace a linked source")
    data = expected[1].replace(ORIGINAL, EXTERNAL)
    stream = tempfile.NamedTemporaryFile(dir=script.parent, delete=False)
    staged = Path(stream.name)
    try:
        with stream:
            stream.write(data)
        staged.chmod(before.st_mode & 0o777)
        os.utime(staged, ns=(before.st_atime_ns, before.st_mtime_ns))
        need(revision(script) == expected, "An unexpected save raced the external edit")
        staged.replace(script)
    except Exception:
        staged.unlink(missing_ok=True)
        raise
    current = revision(script)
    need(current[0][:2] != expected[0][:2] and current[0][2] == expected[0][2]
         and len(current[1]) == len(expected[1]) and current[1] == data,
         "External replacement must preserve size and modification time")
    return current


def run(args, observe=None):
    duplicate = getattr(args, "duplicate", False)
    whole = getattr(args, "whole_path", False)
    retime = getattr(args, "retime", False)
    distance = getattr(args, "by_distance", False)
    need(sum((whole, duplicate, retime, distance)) <= 1, "Choose one camera action")
    if distance:
        from story_camera_retime import DISTANCE_STEPS as steps, verify_distance as validate
        from story_camera_path import seed
        retime = True
    elif retime:
        from story_camera_retime import STEPS as steps, verify as validate
        from story_camera_path import seed
    elif whole:
        from story_camera_path import STEPS as steps, verify as validate, seed
    elif duplicate:
        from story_camera_duplicate import STEPS as steps, verify as validate
    else:
        steps, validate = STEPS, verify
    need(not args.output.exists() and not args.output.is_symlink(), "Use a fresh output path")
    sources = (args.approach, args.beacon, Path(__file__).parent / "storyboard/pier-lights.toml")
    need(all(p.is_file() and p.stat().st_size <= 16 * 1024 * 1024 for p in sources),
         "Expected local fixture inputs")
    originals = [revision(p) for p in sources]
    binary, out, root, script, env = prepare(args)
    for marker in MARKERS[1:]:
        (root / marker).touch(exist_ok=False)
    if duplicate:
        (root / ".mags-camera-duplicate").touch(exist_ok=False)
        env["MAGS_CAMERA_DUPLICATE"] = "1"
    env.update(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CAMERA_EXACT="1", MAGS_CHECK_DRAW="1")
    if whole or retime:
        seed(root, script)
        if retime:
            (root / ".mags-camera-retime").touch(exist_ok=False)
        if distance:
            (root / ".mags-camera-distance").touch(exist_ok=False)
        env["MAGS_CAMERA_EXACT"] = "distance" if distance else "retime" if retime else "path"
    before = snapshot(root)
    expected = revision(script)
    need(script == root / SCRIPT and expected[1].count(ORIGINAL) == 1, "Unexpected replay source")
    replaced = False
    log = out / "input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            end = time.monotonic() + 80
            while app.poll() is None:
                need(time.monotonic() < end, "Exact camera replay timed out")
                trace = rows(log)
                need(revision(script) == expected, "Camera inputs unexpectedly wrote the source")
                if not replaced and len(trace) >= steps.index("race") + 1:
                    need([r["before"] for r in trace] == steps[:steps.index("race") + 1],
                         "Missed the external replacement window")
                    expected = replace_external(root, script, expected)
                    replaced = True
                if observe:
                    observe(app.pid, len(trace))
                time.sleep(.035)
            need(app.returncode == 0, "Editor failed")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=10)

    trace = rows(log, final=True)
    validate(trace)
    need(replaced and revision(script) == expected, "External edit lost or stale source not exercised")
    before[SCRIPT] = hashlib.sha256(expected[1]).hexdigest()
    need(not any(p.is_symlink() for p in root.rglob("*")) and snapshot(root) == before,
         "Unexpected changes to the disconnected project")
    need([revision(p) for p in sources] == originals, "Original fixture input changed")
    report = dict(scope="native disconnected GPUI", observations=len(trace), observedSaves=0,
                  textInput="GPUI focused field",
                  inactiveWindowSteps=[r["before"] for r in trace if not r["windowActive"]],
                  rejectedCollision=True, staleApplyRefused=True, externalSizeAndMtimePreserved=True,
                  externalEditPreserved=True, cameraUndoSteps=1,
                  sourcesUnchanged=True, scriptSha256=before[SCRIPT])
    if distance:
        ready = trace[steps.index("preview")]
        report.update(retimedKeys=3, byDistance=True, rejectedZeroSpan=True, rejectedUnchangedApply=True,
                      imeHeld=True, previewMatched=True, cancelledSecondEdit=True,
                      projectedKeys=len(ready["path"]["projected"]), projectedSpeed=ready["distance"]["speed"])
    elif retime:
        report.update(retimedKeys=3, keyRate=2, rejectedZeroSpan=True, rejectedUnchangedApply=True,
                      imeHeld=True, previewMatched=True, cancelledSecondEdit=True, projectedKeys=5)
    elif whole:
        report.pop("rejectedCollision")
        report.update(wholePathKeys=3, rejectedRetiming=True, rejectedNeighborOverflow=True,
                      imeHeld=True, previewMatched=True, oneKeyComparison=True,
                      cancelledSecondMove=True)
    elif duplicate:
        report.update(duplicatedKeys=1, sourceKeyPreserved=True, previewMatched=True, cancelledSecondCopy=True)
    else:
        report.update(fieldUndo=True, imeHeld=True, exactKeyEdits=1)
    with (out / "result.json").open("x") as result:
        print(json.dumps(report, indent=2), file=result)
    action = ("distance retiming" if distance else "path retiming" if retime else "whole path" if whole
              else "pose duplication" if duplicate else "text Undo")
    print(f"Passed {len(trace)} exact camera observations, {action}, one camera Undo and stale refusal")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--by-distance", action="store_true", help="Balance a linear path and verify projected speeds")
    parser.add_argument("--retime", action="store_true", help="Fit a whole camera path into a shot interval")
    parser.add_argument("--whole-path", action="store_true", help="Preview and translate all keys in one Undo")
    parser.add_argument("--duplicate", action="store_true", help="Preview and duplicate a pose without saving")
    run(parser.parse_args())
