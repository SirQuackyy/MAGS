"""Check real Scene Snap on/off clicks and an attached, cancelled Move handle.

Run the existing North Pier snap-guards lab with MAGS_SNAP_INCREMENT=1,
streaming enabled, MAGS_SNAP_GEOMETRY unset and a clean single-stage scene.
Pass the captured desktop log as the only argument. No Unity requests here.
"""
import json
import math
from pathlib import Path
import sys

from check_snap_guards import CHORDS, check as check_guard, need


def check(text):
    result = check_guard(text)
    trace = iter(line for line in text.splitlines() if line.startswith(
        ("MAGS_INCREMENT_", "MAGS_SNAP_START ", "MAGS_SNAP_TOKEN ", 'MAGS_RECEIPT "begin"')))

    def event(kind, step):
        line = next(trace, "")
        need(line.startswith(kind+" "), f"Expected {kind} for {step}")
        data = json.loads(line.split(" ", 1)[1])
        need(isinstance(data, dict) and data.get("step") == step, "Wrong Snap step")
        return data

    original = None
    captured = []
    for i, step in enumerate(CHORDS):
        click = event("MAGS_INCREMENT_CLICK", step)
        start = event("MAGS_SNAP_START", step)
        need(next(trace, "").startswith('MAGS_RECEIPT "begin"'), "Missing attached gesture")
        grip = event("MAGS_INCREMENT_GRIP", step)
        need(next(trace, "") == "MAGS_SNAP_TOKEN "+step, "Grip checked outside the issued gesture")
        move = click.get("move")
        need(isinstance(move, list) and len(move) == 3 and all(
            type(n) in (int, float) and math.isfinite(n) and n > 0 for n in move), "Invalid Unity increments")
        if original is None:
            original = move
        on = i % 2 == 0
        need(click.get("on") is on and type(click.get("revision")) is int and
             click["revision"] == start["revision"] and move == original, "Wrong click, revision or grid")
        need(type(grip.get("axis")) is int and grip["axis"] == 0 and "increment" in grip and
             (type(grip["increment"]) in (int,float) and grip["increment"] == move[0] if on
              else grip["increment"] is None), "Move handle used a different step")
        captured.append(grip["increment"])
    need(next(trace, None) is None, "Extra increment event")
    return dict(result, scope="Painted on/off and captured X increments with zero displacement",
                toolbarClicks=4, increments=original, captured=captured)


if __name__ == "__main__":
    try:
        print(json.dumps(check(Path(sys.argv[1]).read_text()), indent=2))
    except (ValueError, TypeError, OSError, IndexError, OverflowError) as exc:
        sys.exit(str(exc))
