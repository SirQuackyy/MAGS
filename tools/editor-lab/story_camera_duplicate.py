"""Strict receipts for story_camera_exact.py --duplicate in the disconnected lab."""
import math
from review_inputs import need

STEPS = ("open nudge seek duplicate preview collision reject time apply undo redo again cancel "
         "seek-again copy-race race stale-apply close discard finish").split()
HITS = set("open nudge seek duplicate reject apply again cancel seek-again copy-race stale-apply close".split())
FORMS = {"preview": "1.2", "collision": "1.2", "reject": "0", "time": "0", "apply": "0.875",
         "cancel": "0.9", "race": "1.2", "stale-apply": "1.2", "close": "1.2"}
INVALID = "Keep at least 1 ms between adjacent keys."
STALE = "Script changed on disk. Cancel to reload before editing."


def same(actual, expected):
    if isinstance(expected, list):
        return (isinstance(actual, list) and len(actual) == len(expected)
                and all(same(v, e) for v, e in zip(actual, expected)))
    if isinstance(expected, dict):
        return isinstance(actual, dict) and actual.keys() == expected.keys() and all(
            same(actual[k], v) for k, v in expected.items())
    if isinstance(expected, float):
        return type(actual) in (int, float) and actual == expected
    return type(actual) is type(expected) and actual == expected


def verify(trace):
    need([row.get("before") for row in trace] == STEPS, "Unexpected pose duplication actions")
    for i, row in enumerate(trace):
        name = STEPS[i]
        active = name not in ("open", "finish")
        changed = active and i >= STEPS.index("seek")
        copied = changed and i >= STEPS.index("undo") and name != "redo"
        time = FORMS.get(name)
        stale = name in ("close", "discard") or (name == "stale-apply" and row["stale"] is True)
        invalid = name in ("reject", "time")
        can_apply = not (stale or invalid) if time else None
        cursor = (None if not active else 0. if name in ("nudge", "seek") else
                  .875 if name in ("undo", "again", "cancel", "seek-again") else 1.2)
        pose = [.1 if changed else 0., 2.5, 10.]
        keys = [{"t": 0., "offset": pose}, {"t": 2.4, "offset": [0., 2.5, 10.]}]
        if copied:
            keys.insert(1, {"t": .875, "offset": pose})
        expected = {
            "scene": True, "busy": False, "palette": False, "active": active,
            "custom": changed if active else None, "dirty": changed if active else None,
            "duration": 2.4 if active else None, "selected": int(copied) if active else None,
            "keys": keys if active else None, "planKeys": keys, "cursor": cursor,
            "undo": int(changed) + int(copied) if active else None,
            "redo": int(name == "redo") if active else None, "stale": stale if active else None,
            "marked": False, "focus": 0 if time else None, "applyEnabled": can_apply,
            "fields": [time, "0.1", "2.5", "10"] if time else None,
            "notice": STALE if stale else None,
            "error": INVALID if invalid else STALE if stale and time else None,
        }
        for key, value in expected.items():
            need(key in row and same(row[key], value), f"Wrong {key} before {name}")
        preview, selected = None, None
        if can_apply:
            preview = list(keys)
            selected = 2 if copied else 1
            preview.insert(selected, {"t": float(time), "offset": pose})
        copy = row["copy"]
        for key, value in {"duplicate": True if time else None, "keys": preview, "projected": preview,
                           "selected": selected}.items():
            need(key in copy and same(copy[key], value), f"Wrong duplicate {key} before {name}")
        hit = copy["hit"]
        if name in HITS:
            need(isinstance(hit, list) and len(hit) == 2 and all(type(n) in (int, float)
                 and math.isfinite(n) and n > 0 for n in hit), f"Missing rendered hit before {name}")
        else:
            need(hit is None, f"Unexpected click before {name}")
