"""Verify camera-key editing and a single script save in a fresh, disconnected GPUI lab."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import time
import tomllib

from review_inputs import need
from story_scrub import prepare, snapshot


BASE = [0, 2.5, 10]
INSERT = (1.2, BASE)
X = (1.2, [.1, 2.5, 10])
XY = (1.2, [.1, 2.4, 10])
XYZ = (1.2, [.1, 2.4, 10.1])
R = 1.2 + 1 / 30
MOVED = (R, XYZ[1])

# Each receipt precedes the named input. 'middle' describes the preview plan
# even when the draft is closed. A removed key leaves a custom two-key path.
# step            selected cursor undo redo dirty custom middle
EXPECTED = [
    ("open",        None, None, None, None, None, None, None),
    ("seek",           0,    0,    0,    0, False, False, None),
    ("insert",         0,  1.2,    0,    0, False, False, None),
    ("x-plus",         1,  1.2,    1,    0, True, True, INSERT),
    ("y-minus",        1,  1.2,    2,    0, True, True, X),
    ("z-plus",         1,  1.2,    3,    0, True, True, XY),
    ("retime",         1,  1.2,    4,    0, True, True, XYZ),
    ("undo",           1,    R,    5,    0, True, True, MOVED),
    ("redo",           1,  1.2,    4,    1, True, True, XYZ),
    ("last",           1,    R,    5,    0, True, True, MOVED),
    ("middle",         2,  2.4,    5,    0, True, True, MOVED),
    ("remove",         1,    R,    5,    0, True, True, MOVED),
    ("undo-remove",    1,  2.4,    6,    0, True, True, None),
    ("preview",        1,    R,    5,    1, True, True, MOVED),
    ("save",           1,    R,    5,    1, True, True, MOVED),
    ("reopen",      None, None, None, None, None, None, MOVED),
    ("reset",          0,    0,    0,    0, False, True, MOVED),
    ("discard",        0,    0,    1,    0, True, False, None),
    ("finish",      None, None, None, None, None, None, MOVED),
]


def near(value, expected):
    return type(value) in (int, float) and math.isfinite(value) and abs(value - expected) < 1e-6


def check_keys(keys, middle, where, *, planned=False):
    expected = [(0, BASE), (2.4, BASE)]
    if middle is not None:
        expected.insert(1, middle)
    need(isinstance(keys, list) and len(keys) == len(expected), f"Key count in {where}")
    for i, (key, (t, offset)) in enumerate(zip(keys, expected)):
        need(isinstance(key, dict) and set(key) == {"t", "offset"}, f"Key shape in {where}")
        need(near(key["t"], round(t, 3) if planned else t), f"Key {i} time in {where}")
        v = key["offset"]
        need(isinstance(v, list) and len(v) == 3 and all(map(near, v, offset)),
             f"Key {i} offset in {where}")


def verify(trace, curves=False):
    expected = EXPECTED.copy()
    if curves:
        expected[13:15] = [
            (step, 1, R, undo, redo, True, True, MOVED)
            for step, undo, redo in [
                ("linear", 5, 1), ("linear-preview", 6, 0), ("hold", 6, 0),
                ("hold-preview", 7, 0), ("again", 7, 0), ("undo-mode", 7, 0),
                ("redo-mode", 6, 1), ("preview", 7, 0), ("save", 7, 0),
            ]
        ]
    need(len(trace) == len(expected), "Incomplete or repeated camera input")
    for row, (step, selected, cursor, undo, redo, dirty, custom, middle) in zip(trace, expected):
        need(row["before"] == step, f"Expected input {step}")
        active = selected is not None
        for name, value in (("scene", True), ("busy", False), ("palette", False), ("active", active),
                            ("dirty", dirty), ("custom", custom), ("stale", False if active else None),
                            ("selected", selected), ("undo", undo), ("redo", redo)):
            need(type(row[name]) is type(value) and row[name] == value, f"{name} before {step}")
        if curves:
            mode = "auto"
            if step in ("linear-preview", "hold", "redo-mode"):
                mode = "linear"
            if step in ("hold-preview", "again", "undo-mode", "preview", "save", "reopen", "reset", "finish"):
                mode = "hold"
            need(row["curve"] == (mode if active else None) and row["planCurve"] == mode, f"Curve before {step}")
            if active and mode != "auto":
                sample = BASE if mode == "hold" else [a+(b-a)*1.2/R for a,b in zip(BASE, MOVED[1])]
                need(len(row["sample"]) == 3 and all(map(near, row["sample"], sample)), f"Curve guide before {step}")
        if active:
            need(near(row["cursor"], cursor) and near(row["duration"], 2.4), f"Ruler before {step}")
            check_keys(row["keys"], middle, f"draft before {step}")
        else:
            need(all(row[k] is None for k in ("cursor", "duration", "keys")), f"Open draft before {step}")
        check_keys(row["planKeys"], middle, f"plan before {step}", planned=True)
        if step == "reopen":
            need(isinstance(row["notice"], str) and row["notice"].startswith("Saved to script"),
                 "No script save acknowledgement")
        else:
            need(row["notice"] is None, f"Unexpected notice before {step}")


def verify_saved(original, saved, curves=False):
    if curves:
        field = b'camera_interpolation = "hold"\n'
        need(saved.count(field) == 1 and tomllib.loads(saved.decode())["shot"][0].get("camera_interpolation") == "hold",
             "Hold interpolation must be saved once on the approach shot")
        saved = saved.replace(field, b"")
    before, after = (tomllib.loads(data.decode()) for data in (original, saved))
    need(before["shot"][0]["id"] == "approach", "Unexpected fixture shot")
    old, new = (data.splitlines(keepends=True) for data in (original, saved))
    ids = [i for i, line in enumerate(old) if line.strip() == b'id = "approach"']
    need(len(ids) == 1 and len(new) == len(old) + 1, "Expected one camera line")
    i = ids[0]
    need(new[i].startswith(b"camera_keys = [") and new[i].rstrip().endswith(b"]")
         and new[:i] + new[i + 1:] == old, "Save changed other bytes or inserted at the wrong shot")
    keys = after["shot"][0].pop("camera_keys", None)
    check_keys(keys, MOVED, "saved script")
    need(after == before, "Other shot or cue changed")


def revision(path):
    need(path.is_file() and not path.is_symlink(), "Expected a regular fixture file")
    with path.open("rb") as source:
        stat = os.fstat(source.fileno())
        return (stat.st_dev, stat.st_ino, stat.st_mtime_ns, stat.st_ctime_ns), source.read()


class SaveCheck:
    """Watch for early writes, including rewrites with identical bytes, and writes after Save."""
    def __init__(self, original, curves=False):
        self.curves = curves
        self.original = original
        self.saw_preview = False
        self.saved = None

    def observe(self, step, current):
        if self.saved is not None:
            need(current == self.saved, "Script changed again after save")
        elif step not in ("save", "reopen", "reset", "discard", "finish"):
            need(current == self.original, "Camera draft wrote before Save")
            if step == "preview":
                self.saw_preview = True
        elif current != self.original:
            need(step == "save", "Missed the save window before reopening the draft")
            need(self.saw_preview, "No unchanged draft observed during preview")
            verify_saved(self.original[1], current[1], self.curves)
            self.saved = current
        else:
            need(step == "save", "No saved script at reopen")


def rows(log, *, final=False):
    trace = []
    for line in log.read_bytes().splitlines(keepends=True):
        if line.startswith(b"MAGS_CAMERA ") and (final or line.endswith(b"\n")):
            trace.append(json.loads(line.removeprefix(b"MAGS_CAMERA ")))
    return trace


def run(args, observe=None):
    need(not args.output.exists() and not args.output.is_symlink(), "Use a fresh output path")
    originals = (args.approach, args.beacon, Path(__file__).parent / "storyboard/pier-lights.toml")
    need(all(p.is_file() and p.stat().st_size <= 16 * 1024 * 1024 for p in originals),
         "Expected local fixture inputs")
    inputs = [revision(p) for p in originals]
    binary, out, root, script, env = prepare(args)
    for marker in (".mags-trim-test", ".mags-camera-test"):
        (root / marker).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_CAMERA_KEYS="1", MAGS_CHECK_DRAW="1")
    curves = getattr(args, "curves", False)
    env.pop("MAGS_CAMERA_EXACT", None)
    env.pop("MAGS_CAMERA_CURVES", None)
    if curves:
        env["MAGS_CAMERA_CURVES"] = "1"
        (root / ".mags-camera-curves").touch(exist_ok=False)
    before = snapshot(root)
    writes = SaveCheck(revision(script), curves)
    log = out / "input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            start = time.monotonic()
            while app.poll() is None:
                need(time.monotonic() - start < 75, "Camera replay timed out")
                # Capture the script first. An atomic save may occur just after its receipt.
                current = revision(script)
                trace = rows(log)
                writes.observe(trace[-1]["before"] if trace else None, current)
                if observe:
                    observe(app.pid, len(trace))
                time.sleep(.035)
            need(app.returncode == 0, "Editor failed")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=10)
    trace = rows(log, final=True)
    verify(trace, curves)
    writes.observe("finish", revision(script))
    before[script.relative_to(root)] = hashlib.sha256(writes.saved[1]).hexdigest()
    need(not any(p.is_symlink() for p in root.rglob("*")) and snapshot(root) == before,
         "Unexpected changes to the disconnected project")
    need([revision(p) for p in originals] == inputs, "Original fixture input changed")
    report = dict(scope="native disconnected GPUI", observations=len(trace), observedSaves=1,
                  savedShot="approach", sourcesUnchanged=True, scriptSha256=before[script.relative_to(root)])
    with (out / "result.json").open("x") as result:
        print(json.dumps(report, indent=2), file=result)
    print(f"Passed {len(trace)} GPUI camera observations, one observed script save and reset discard")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--curves", action="store_true", help="Check Auto, Linear and Hold, then save Hold")
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
