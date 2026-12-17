"""Strict before-input receipts for the disconnected Exact values whole-path lab."""
import math
import os
from pathlib import Path
import tomllib

from review_inputs import need
from story_camera_duplicate import same, STALE

STEPS = ("open next exact scope mark ime-enter invalid reject restore focus-x overflow block x "
         "focus-y y focus-z z single local resume preview apply undo redo edit-again all-again "
         "back-x alter cancel edit-race race-all race-x change race stale-apply close discard finish").split()
HITS = {"open": 8, "next": 23, "exact": 0, "scope": 6, "ime-enter": 6, "reject": 1, "block": 1,
        "single": 6, "resume": 6, "apply": 1, "edit-again": 0, "all-again": 6, "cancel": 2,
        "edit-race": 0, "race-all": 6, "stale-apply": 1, "close": 2}
CONFLICT = "Whole path keeps timing. Reset time to 1.125123 s or switch to one key."
LIMIT = "Key 3 · Keep the position within 1000 units of the origin."
SEED = '''id = "approach"
camera_interpolation = "linear"
camera_keys = [
    { t = 0.0, offset = [1.0, 2.0, 3.0] },
    { t = 1.125123, offset = [4.0, 5.0, 6.0] },
    { t = 2.4, offset = [10.0, 11.0, 12.0] },
]'''


def seed(root, script):
    need(root.resolve() == root and root.name == "Project"
         and script == root / "Design/cutscenes/pier-lights.toml"
         and script.resolve() == script and script.is_file() and script.stat().st_nlink == 1
         and script.stat().st_size < 65536
         and not any(os.path.lexists(root / p) for p in (".git", "ProjectSettings"))
         and all((root / m).is_file() and not (root / m).is_symlink()
                 and (root / m).stat().st_size == 0 for m in
                 (".mags-disposable", ".mags-trim-test", ".mags-camera-test", ".mags-camera-exact")),
         "Requires a fresh marked disconnected project")
    body = script.read_text()
    shot = tomllib.loads(body)["shot"][0]
    need(body.count('id = "approach"') == 1 and "camera_keys" not in body
         and "camera_interpolation" not in body and shot["id"] == "approach" and shot["duration"] == 2.4
         and shot["subject"] == "Pier Lantern" and shot["camera"] == "wide", "Unexpected shot")
    (root / ".mags-camera-path").touch(exist_ok=False)
    script.write_text(body.replace('id = "approach"', SEED))


def form(step):
    """Scope/focus before the input, along with every raw field string."""
    t = "1.125123"
    if step in ("scope", "mark", "ime-enter", "invalid", "reject", "restore", "focus-x"):
        value = "1" if step in ("ime-enter", "invalid") else "1.25" if step in ("reject", "restore") else t
        return step != "scope", 0, [value, "4", "5", "6"]
    if step in ("overflow", "block", "x", "focus-y"):
        x = "995" if step in ("block", "x") else "4" if step == "overflow" else "-2"
        return True, 1, [t, x, "5", "6"]
    if step in ("y", "focus-z"):
        return True, 2, [t, "-2", "5" if step == "y" else "9", "6"]
    if step in ("z", "single", "local", "resume", "preview", "apply"):
        return step not in ("local", "resume"), 3, [t, "-2", "9", "6" if step == "z" else "18"]
    if step in ("all-again", "back-x", "race-all", "race-x"):
        return step in ("back-x", "race-x"), 0, [t, "-2", "9", "18"]
    if step in ("alter", "cancel", "change", "race", "stale-apply", "close"):
        x = "-2" if step in ("alter", "change") else "8" if step == "cancel" else "7"
        return True, 1, [t, x, "9", "18"]
    return None, None, None


def keys(anchor, *, fixed_neighbors=None, clip=False):
    # One-key edits keep the current draft's two neighbors. After Redo these
    # are the translated endpoints even when the form reopens in one-key mode.
    x, y, z = anchor if fixed_neighbors is None else fixed_neighbors
    return [{"t": 0., "offset": [x - 3., y - 3., z - 3.]},
            {"t": 1.125 if clip else 1.125123, "offset": anchor},
            {"t": 2.4, "offset": [x + 6., y + 6., z + 6.]}]


def expected(step, stale):
    active = step not in ("open", "finish")
    moved = active and STEPS.index(step) >= STEPS.index("undo") and step != "redo"
    anchor = [-2., 9., 18.] if moved else [4., 5., 6.]
    all_keys, focus, fields = form(step)
    marked = step in ("ime-enter", "invalid")
    error = (STALE if stale and fields else CONFLICT if step in ("reject", "restore")
             else LIMIT if step in ("block", "x") else None)
    valid = not (marked or stale or error) if fields else None
    pose = list(map(float, fields[1:])) if valid else None
    fixed = None if all_keys else anchor
    path = {"all": all_keys, "mode": "linear", "slot": HITS.get(step),
            "keys": keys(pose, fixed_neighbors=fixed) if valid else None,
            "projected": keys(pose, fixed_neighbors=fixed, clip=True) if valid and pose != anchor else None}
    return dict(before=step, scene=True, windowActive=True, busy=False, palette=False, active=active,
                selected=int(step != "next") if active else None,
                cursor=(0. if step == "next" else 1.125123) if active else None,
                custom=True if active else None, dirty=moved if active else None,
                duration=2.4 if active else None, stale=stale if active else None,
                keys=keys(anchor) if active else None, planKeys=keys(anchor, clip=True),
                undo=int(moved) if active else None, redo=int(step == "redo") if active else None,
                fields=fields, focus=focus, marked=marked, error=error, applyEnabled=valid,
                notice=STALE if stale else None, path=path)


def verify(trace):
    need([r.get("before") for r in trace] == STEPS, "Wrong whole-path input order")
    for row in trace:
        step = row["before"]
        stale = step in ("close", "discard") or (step == "stale-apply" and row.get("stale") is True)
        want = expected(step, stale)
        path = row.get("path")
        need(isinstance(path, dict) and "hit" in path, f"Missing measured input before {step}")
        hit = path["hit"]
        if step in HITS:
            need(isinstance(hit, list) and len(hit) == 2 and all(type(v) in (int, float)
                 and math.isfinite(v) and v > 0 for v in hit), f"Missing rendered hit before {step}")
        else:
            need(hit is None, f"Unexpected click before {step}")
        want["path"]["hit"] = hit
        for key, value in want.items():
            need(key in row and same(row[key], value), f"Wrong camera property {key} before {step}")
