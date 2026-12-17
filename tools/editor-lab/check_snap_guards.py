"""Check attached GPUI/Unity cancellation evidence only. No geometry support is inferred.

MAGS_CHECK_INPUT=snap-guards MAGS_SNAP_DISPOSABLE=1 MAGS_SNAP_PID=<verified Editor PID>
with MAGS_EDITOR=1 and MAGS_EDITOR_LAB set to the canonical marked North Pier lab.
Use a debug-assertion desktop with streaming enabled and a clean main stage.
This script only reads the resulting log.
"""
import json
from pathlib import Path
import re
import sys

CHORDS = ("v", "shift-v", "ctrl-shift", "cmd-shift")


def need(ok, message):
    if not ok:
        raise ValueError(message)


def check(text):
    relevant = [s for s in text.splitlines() if s.startswith(
        ("MAGS_SNAP_", "MAGS_RECEIPT", "MAGS_PROPOSAL", "MAGS_INPUT_TIMEOUT"))]
    events = iter(relevant)

    def exact(expected):
        need(next(events, None) == expected, f"Missing or unexpected action before {expected}")

    def receipt(action):
        expression = rf'MAGS_RECEIPT "{action}" ok=true ms=[0-9]+'
        need(re.fullmatch(expression, next(events, "")), f"Missing, failed, out-of-order or extra {action} request")

    def read(kind, step):
        line = next(events, "")
        tag = "MAGS_SNAP_" + kind + " "
        need(line.startswith(tag), f"Expected {kind} for {step}")
        value = json.loads(line[len(tag):])
        need(isinstance(value, dict) and value.get("step") == step, f"Wrong step at {kind}")
        return value

    original = None
    sequence = 0
    exact("MAGS_SNAP_SESSION verified")
    receipt("select")
    for step in CHORDS:
        before = read("START", step)
        receipt("begin")
        exact(f"MAGS_SNAP_TOKEN {step}")
        block = read("BLOCK", step)
        need(all(block.get(flag) is True for flag in ("zeroDelta", "beforeRelease", "focused")),
             "Cancellation must precede mouse-up with no displacement")
        receipt("cancel")
        receipt("snapshot")
        after = read("READ", step)
        for row in (before, after):
            for field in ("seq", "stream", "revision", "projection", "tree"):
                need(type(row.get(field)) is int and row[field] >= (0 if field == "stream" else 1),
                     "Invalid camera or object identity")
            need(row["seq"] > sequence, "Stalled camera")
            sequence = row["seq"]
            hashes = row.get("sha")
            need(isinstance(hashes, list) and len(hashes) == 2 and
                 all(isinstance(h, str) and re.fullmatch("[0-9a-f]{64}", h) for h in hashes),
                 "Missing scene or metadata digest")
            key = tuple(row[k] for k in ("stream", "sha", "revision", "projection", "tree"))
            if original is None:
                original = key
            need(key == original, "Changed stream, scene bytes, metadata, revision, hierarchy or handle")
        need(after.get("dirty") is False and after.get("samePose") is True and after.get("held") is False,
             "Unverified pose, dirty scene or stuck modifier")
    exact("MAGS_SNAP_DONE guard-only")
    need(next(events, None) is None, "Additional operation after completion")
    return {"scope": "cancellation only", "geometryVerified": False, "keys": list(CHORDS),
            "beginReceipts": len(CHORDS), "cancellationsBeforeRelease": len(CHORDS),
            "independentReadbacks": len(CHORDS), "commits": 0, "sceneAndMetaUnchanged": True}


if __name__ == "__main__":
    print(json.dumps(check(Path(sys.argv[1]).read_text()), indent=2))
