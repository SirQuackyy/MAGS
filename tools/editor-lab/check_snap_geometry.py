"""Verify one cancel-only PierLab.CreateSnap camera query sequence, without Editor calls."""
import json
import math
from pathlib import Path
import re
import sys

# The camera, cubes, transforms and nesting are defined by Editor/PierLab.cs.
SAMPLES = (
    ("sourceVertex", 0.552646, 0.395582, (1.203125, 2.2, 0.516375)),
    ("targetVertex", 0.196039, 0.731181, (-2.15, -0.04, -3.56)),
    ("surface", 0.474428, 0.623015, (0.0, -0.04, 0.0)),
    ("surface", 0.15, 0.04, None),
)


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def check(text):
    events = iter(line for line in text.splitlines() if line.startswith(
        ("MAGS_SNAP_", "MAGS_RECEIPT", "MAGS_PROPOSAL", "MAGS_GEOMETRY_", "MAGS_INPUT_TIMEOUT")))
    durations = []

    def receipt(op):
        match = re.fullmatch(rf'MAGS_RECEIPT "{op}" ok=true ms=([0-9]+)', next(events, ""))
        require(match, f"Missing, extra or rejected {op}")
        return int(match[1])

    require(next(events, "") == "MAGS_SNAP_SESSION verified", "Missing verified lab identity")
    receipt("select")
    receipt("begin")
    floor = re.fullmatch(r"MAGS_GEOMETRY_START ([0-9]+)", next(events, ""))
    require(floor, "No probe watermark")
    sequence = int(floor[1])
    points = []
    for kind, x, y, expected in SAMPLES:
        durations.append(receipt("snapQuery"))
        line = next(events, "")
        prefix = "MAGS_GEOMETRY_QUERY "
        require(line.startswith(prefix), "Missing geometry observation")
        item = json.loads(line[len(prefix):])
        require(isinstance(item, dict) and item.get("kind") == kind and
                item.get("x") == x and item.get("y") == y, "Changed pointer or query type")
        seq = item.get("sequence")
        require(type(seq) is int and seq > sequence, "Stale or duplicated painted sequence")
        sequence = seq
        point = item.get("point")
        if expected is None:
            require(item.get("hit") is False and item.get("issue") == "miss" and point is None
                    and item.get("vertex") is None and item.get("triangle") is None, "Sky must be a miss")
            continue
        require(item.get("hit") is True and item.get("issue") == "", "Expected a definite hit")
        require(type(item.get("triangle")) is int and 0 <= item["triangle"] < 12, "Missing cube triangle")
        if kind == "surface":
            require(item.get("vertex") is None, "Surface is not a vertex")
        else:
            require(type(item.get("vertex")) is int and 0 <= item["vertex"] < 24, "Missing cube vertex")
        require(isinstance(point, list) and len(point) == 3 and all(
            type(v) in (int, float) and math.isfinite(v) for v in point), "Invalid point")
        tolerance = 0.001 if kind == "surface" else 0.00002
        require(math.dist(expected, point) < tolerance, "Wrong Unity world point")
        points.append(point)
    receipt("cancel")
    receipt("snapshot")
    require(next(events, "") == "MAGS_GEOMETRY_END clean" and next(events, None) is None,
            "Missing final hash and selection verification or unexpected operation")
    return {"scope": "read-only camera geometry", "queriesMs": durations, "points": points,
            "miss": "sky", "commits": 0, "cancelled": True}


if __name__ == "__main__":
    print(json.dumps(check(Path(sys.argv[1]).read_text()), indent=2))
