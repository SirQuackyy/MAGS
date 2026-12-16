"""Validate MAGS_CHECK_INPUT=handles against the attached North Pier lab log."""
import json
import math
from pathlib import Path
import re
import sys


def check(text):
    def need(ok, message):
        if not ok:
            raise ValueError(message)

    steps = ("ctrl-1 w z x held-z ctrl-3 inspector-z inspector-x ctrl-1 e r scale-x "
             "w x z other e shear-x w x e recover-x finish").split()
    toggles = {2, 3, 13, 14, 19, 21}
    tools = [None, None, 1, 1, 1, 1, 1, 1, 1, 1, 2, 3, 3, 1, 1, 1, 1, 2, 2, 1, 1, 2, 2]
    expected, received = "select", None
    observations = []
    for line in text.splitlines():
        need(not line.startswith(("MAGS_HANDLES_FAILED", "MAGS_INPUT_TIMEOUT")), "Replay failed")
        if line.startswith("MAGS_RECEIPT "):
            match = re.fullmatch(r'MAGS_RECEIPT "(select|handleMode)" ok=true ms=\d+', line)
            need(match and expected == match[1] and received is None,
                 "Unexpected Unity request, failure or duplicate")
            received = match[1]
        if not line.startswith("MAGS_HANDLES "):
            continue
        row = json.loads(line.split(" ", 1)[1])
        i = len(observations)
        need(i < len(steps) and row["step"] == steps[i], "Unexpected input")
        need(expected == received, "Missing receipt")
        need(row["panel"] == ("Inspector" if i in (6, 7, 8) else "Scene"), "Wrong focus")
        need(row["selection"] == int(i >= 16) and row["dirty"] is False, "Selection or scene changed")
        need(row["center"] is (3 <= i <= 14), "Unconfirmed center")
        need(row["global"] is (4 <= i <= 13 or i in (20, 21)), "Unconfirmed basis")
        need(row["rotationIssue"] == ("shear" if i >= 16 else ""), "Incorrect rotation eligibility")
        need(row["projection"] > 0 and len(row["pivot"]) == 2
             and all(0 <= v <= 1 for v in row["pivot"]), "Invalid projection")
        if tools[i] is not None:
            need(row["tool"] == tools[i], "Wrong transform tool")
            need(row["globalShown"] is (row["global"] and tools[i] != 3), "Wrong displayed basis")
            need(row["globalDisabled"] is (i in (11, 12, 17, 18, 22)), "Wrong mode eligibility")
            need(row["gizmo"] is (i != 21), "Unsafe or missing gizmo")
        if observations:
            prev = observations[-1]
            need(row["seq"] > prev["seq"] and row["stream"] == prev["stream"], "Stale image or reconnect")
            need(row["projection"] > prev["projection"] if expected else
                 row["projection"] == prev["projection"], "Stale or unexpected handle update")
            need(row["revision"] > prev["revision"] if i == 16 else
                 row["revision"] == prev["revision"], "Selection revision changed unexpectedly")
        observations.append(row)
        received = None
        expected = "handleMode" if i in toggles else "select" if i == 15 else None

    need(len(observations) == len(steps) and not received, "Incomplete replay")
    pivot, center = (observations[i]["pivot"] for i in (2, 3))
    need(math.dist(pivot, center) > 0.01, "Projected center did not move")
    need(all(math.dist(row["pivot"], center if row["center"] else pivot) < 0.001
             for row in observations[:16]), "Projected pivot drift")
    return {"shortcuts": ["K29", "K30"], "observations": len(observations),
            "modeChanges": len(toggles), "sceneEdits": 0,
            "verified": ["Center / Pivot", "Global / Local", "held key", "Inspector",
                         "Scale stays local", "uneven parent scale", "Local recovery"]}


if __name__ == "__main__":
    print(json.dumps(check(Path(sys.argv[1]).read_text()), indent=2))
