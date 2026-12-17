"""Check one cancel-only PierLab.CreateSnap run offline.

For a verified plan-v1 disposable lab, capture the desktop's full input.log with
MAGS_SNAP_GEOMETRY=1 MAGS_SNAP_PLAN=1 MAGS_TRACE_STREAM=1. Then run
python3 tools/editor-lab/check_snap_geometry.py --plan /path/to/input.log
Omit --plan for the original four observations (extract.log is also accepted).
No application is launched and no scene file is opened by this verifier.
"""
import argparse
import json
import math
from pathlib import Path
import re

# Editor/PierLab.cs projects these world points from (4,3,-7) looking at
# (0,1,1), 60 degrees vertical, 16:9. Image UVs have a top-left origin.
SAMPLES = (
    ("sourceVertex", 0.552646, 0.395582, (1.203125, 2.2, 0.516375)),
    ("targetVertex", 0.196039, 0.731181, (-2.15, -0.04, -3.56)),
    ("surface", 0.474428, 0.623015, (0.0, -0.04, 0.0)),
    ("surface", 0.15, 0.04, None),
)
# Plank 1, directly below the first lantern cap corner along Pier's local Y.
BELOW = ("surface", 0.5495986482474646, 0.6258030918702095, (1.203125, -0.04, 0.516375))


def project(point):
    x, y, z = (a - b for a, b in zip(point, (4, 3, -7)))
    depth = (-4*x - 2*y + 8*z) / math.sqrt(84)
    right = (2*x + z) / math.sqrt(5)
    up = (-2*x + 20*y + 4*z) / math.sqrt(420)
    scale = math.sqrt(3) / (2*depth)
    return 0.5 + right * scale * 9/16, 0.5 - up * scale


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "Duplicate JSON evidence field")
    return obj


def number(v):
    return type(v) in (int, float) and abs(v) <= 100000 and math.isfinite(v)


def point_at(point, expected, tolerance):
    require(isinstance(point, list) and len(point) == 3 and all(map(number, point)), "Invalid point")
    require(math.dist(expected, point) < tolerance, "Wrong Unity world point")


def evidence(text, plan):
    """Index fresh GPUI paints by log position, independently of command receipts."""
    events, received, painted = [], {}, {}
    stream = size = sample = last_pixel = None
    for index, line in enumerate(text.splitlines()):
        if "MAGS_" not in line:
            require("panicked at" not in line and "Traceback (most recent call last)" not in line,
                    "Failed replay")
            continue
        require(line.startswith("MAGS_") and line.count("MAGS_") == 1, "Mixed evidence line")
        if match := re.fullmatch(r"MAGS_CAMERA stream=([0-9]+) connected", line):
            require(stream is None and match[1] == "0", "Camera reconnected or replaced")
            stream = int(match[1])
        elif match := re.fullmatch(r"MAGS_RESOLUTION ([0-9]+) ([0-9]+) ([0-9]+)", line):
            require(stream == int(match[1]) and size is None, "Changed camera identity")
            size = tuple(map(int, match.groups()[1:]))
            require(size in ((1280, 720), (960, 540)), "Unexpected camera dimensions")
        elif match := re.fullmatch(r"MAGS_PIXELS ([0-9]+) ([0-9]+) ([0-9]+) ([0-9]+)", line):
            camera, seq, ack, pixels = map(int, match.groups())
            require(size and camera == stream and ack == 0 and seq > (last_pixel or 0),
                    "Unverified or moving camera")
            require((sample is None or pixels == sample) and 0 < pixels < 2**64, "Scene pixels changed")
            last_pixel, sample = seq, pixels
        elif match := re.fullmatch(r"MAGS_RX scene ([0-9]+) ([0-9]+) ([0-9]+) [0-9]+ [0-9]+", line):
            seq, capture, arrival = map(int, match.groups())
            require(seq == last_pixel and seq not in received and 0 < capture <= arrival,
                    "Missing or duplicated Scene pixels")
            received[seq] = (capture, arrival)
        elif match := re.fullmatch(r"MAGS_FRAME ([0-9]+) ([0-9]+) ([0-9]+)", line):
            seq, age, stamp = map(int, match.groups())
            require(seq in received and received[seq][0] == stamp-age and received[seq][1] <= stamp,
                    "Paint does not match a received Scene frame")
            if age <= 250:
                painted.setdefault(seq, index)
        else:
            # Includes unknown actions, proposals, reconnects, failed receipts,
            # mixed runs and timeouts. None may be silently filtered away.
            events.append((index, line))
    if plan:
        require(size and painted, "Plan verification requires the full camera trace")
    return iter(events), painted, size


def check(text, plan=False):
    events, painted, size = evidence(text, plan)
    durations = []

    def take():
        return next(events, (-1, ""))

    def receipt(op):
        index, line = take()
        match = re.fullmatch(rf'MAGS_RECEIPT "{op}" ok=true ms=([0-9]+)', line)
        require(match, f"Missing, extra or rejected {op}")
        if op == "snapQuery":
            durations.append(int(match[1]))
        return index

    def observation(name, keys):
        prefix = "MAGS_GEOMETRY_" + name + " "
        line = take()[1]
        require(line.startswith(prefix), "Missing geometry observation")
        item = json.loads(line[len(prefix):], object_pairs_hook=unique)
        require(isinstance(item, dict) and set(item) == set(keys.split()), "Unexpected observation fields")
        return item

    def frame(seq, after, receipt_index):
        require(type(seq) is int and after < seq < 2**63, "Stale or duplicated painted sequence")
        if plan:
            require(seq in painted and painted[seq] < receipt_index, "Missing fresh paint before receipt")
        return seq

    require(take()[1] == "MAGS_SNAP_SESSION verified", "Missing verified lab identity")
    receipt("select")
    receipt("begin")
    floor = re.fullmatch(r"MAGS_GEOMETRY_START ([0-9]+)", take()[1])
    require(floor, "No probe watermark")
    sequence = int(floor[1])
    points = []
    for kind, x, y, expected in SAMPLES:
        stamp = receipt("snapQuery")
        item = observation("QUERY", "kind x y sequence point hit issue triangle vertex")
        require(item["kind"] == kind and item["x"] == x and item["y"] == y, "Changed pointer or query type")
        sequence = frame(item["sequence"], sequence, stamp)
        point = item["point"]
        if expected is None:
            require(item["hit"] is False and item["issue"] == "miss" and point is None
                    and item["vertex"] is None and item["triangle"] is None, "Sky must be a miss")
            continue
        require(item["hit"] is True and item["issue"] == "", "Expected a definite hit")
        require(type(item["triangle"]) is int and 0 <= item["triangle"] < 12, "Missing cube triangle")
        if kind == "surface":
            require(item["vertex"] is None, "Surface is not a vertex")
        else:
            require(type(item["vertex"]) is int and 0 <= item["vertex"] < 24, "Missing cube vertex")
        point_at(point, expected, 0.001 if kind == "surface" else 0.00002)
        points.append(point)

    plans = []
    if plan:
        for (kind, x, y, expected), issue in ((SAMPLES[1], "offAxis"), (BELOW, "")):
            source_receipt = receipt("snapQuery")
            target_receipt = receipt("snapQuery")
            item = observation("PLAN", "source sourceSequence sourceX sourceY target x y sequence kind candidate")
            source = frame(item["sourceSequence"], sequence, source_receipt)
            sequence = frame(item["sequence"], source, target_receipt)
            require(item["kind"] == kind and (item["x"], item["y"]) == (x, y)
                    and (item["sourceX"], item["sourceY"]) == SAMPLES[0][1:3], "Changed plan pointer")
            point_at(item["source"], SAMPLES[0][3], 0.00002)
            point_at(item["target"], expected, 0.00002)
            require(item["source"] == points[0] and (not issue or item["target"] == points[1]),
                    "Changed vertex identity")
            require(math.dist(project(item["source"]), SAMPLES[0][1:3]) < 0.000002
                    and math.dist(project(item["target"]), (x, y)) < 0.000002, "Unexpected projection")
            candidate = item["candidate"]
            fields = {"issue", "sourceSequence", "axis", "global"}
            if not issue:
                fields.update(("value", "position"))
            require(isinstance(candidate, dict) and set(candidate) == fields and candidate["issue"] == issue,
                    "Wrong move outcome or leaked value on refusal")
            require(type(candidate["sourceSequence"]) is int and candidate["sourceSequence"] == source
                    and type(candidate["axis"]) is int and candidate["axis"] == 1
                    and candidate["global"] is False, "Wrong candidate source, axis or coordinate space")
            if not issue:
                position = candidate["position"]
                point_at(position, (0, -2.24, 0), 0.00002)
                require(number(candidate["value"]) and candidate["value"] == position[1]
                        and position[0] == position[2] == 0, "Move is not constrained to local Y")
                reached = [a+b for a, b in zip(item["source"], position)]
                require(math.dist(reached, item["target"]) <= 0.00001, "Move misses the verified surface")
            plans.append(item)

    receipt("cancel")
    receipt("snapshot")
    require(take()[1] == "MAGS_GEOMETRY_END clean" and next(events, None) is None,
            "Missing final hash and selection verification or unexpected operation")
    result = {"scope": "read-only camera geometry", "queriesMs": durations, "points": points,
              "miss": "sky", "commits": 0, "cancelled": True}
    if plan:
        result.update(scope="read-only constrained Move plan", resolution=list(size), plans=plans)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--plan", action="store_true", help="require both plan pairs and complete stream trace")
    parser.add_argument("log", type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(check(args.log.read_text(), plan=args.plan), indent=2))
    except (OSError, ValueError, RecursionError) as exc:
        parser.error(str(exc))
