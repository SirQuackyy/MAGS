"""Separate Unity-to-socket, conversion, paint and sampled visibility timing."""
import argparse
import json
import math
from pathlib import Path


def percentile(values):
    return sorted(values)[math.ceil(.95 * len(values)) - 1] if values else None


def summarize(trace, samples=()):
    # A repeated sequence after an Editor reload is not the same frame.
    # Keep both the surface and capture time as well as the sequence.
    arrivals = {}
    paints = {}
    invalid = 0
    resolutions = set()
    for raw in trace:
        values = raw.split()
        if not values:
            continue
        try:
            if values[0] == "MAGS_RESOLUTION":
                _, stream, width, height = values
                if not stream.isdecimal() or (width, height) not in {("1280", "720"), ("960", "540")}:
                    raise ValueError()
                resolutions.add(f"{width}x{height}")
            elif values[0] == "MAGS_RX":
                _, surface, seq, capture, received, conversion, dropped = values
                if surface not in ("scene", "game"):
                    raise ValueError()
                key = (surface, int(seq), int(capture))
                if int(received) < key[2] or int(conversion) < 0:
                    raise ValueError()
                arrivals[key] = (int(received), int(conversion), int(dropped))
            elif values[0] in ("MAGS_FRAME", "MAGS_GAME_FRAME"):
                _, seq, age, stamp = values
                key = ("scene" if values[0] == "MAGS_FRAME" else "game",
                       int(seq), int(stamp) - int(age))
                if int(age) < 0:
                    raise ValueError()
                paints.setdefault(key, int(stamp))
        except (TypeError, ValueError):
            invalid += 1
    result = {"invalid_timestamps_or_rows": invalid}
    if resolutions:
        result["resolutions"] = sorted(resolutions)
    for surface in ("scene", "game"):
        rx = [(k, v) for k, v in arrivals.items() if k[0] == surface]
        shown = [(k, v) for k, v in paints.items() if k[0] == surface]
        matched = [(k, v) for k, v in shown if k in arrivals and v >= arrivals[k][0]]
        if not rx and not shown:
            continue
        def gaps(rows):
            return max((b - a for a, b in zip(rows, rows[1:])), default=None)
        result[surface] = dict(
            arrivals=len(rx), paints=len(shown), matched=len(matched),
            capture_to_arrival_p95_ms=percentile([v[0] - k[2] for k, v in rx]),
            convert_p95_us=percentile([v[1] for _, v in rx]),
            arrival_to_paint_p95_ms=percentile([v - arrivals[k][0] for k, v in matched]),
            capture_to_paint_p95_ms=percentile([v - k[2] for k, v in shown]),
            max_arrival_gap_ms=gaps([v[0] for _, v in rx]),
            max_paint_gap_ms=gaps([v for _, v in shown]),
            max_reported_drops=max((v[2] for _, v in rx), default=None))
    # Keep intervals with changes in visibility separate from stable samples.
    groups = {}
    previous, last = None, 0
    # Require consecutive observations of MAGS in front with Unity behind it.
    # Startup and transitions still count toward whole-run throughput.
    paired = True
    intervals = []
    longest_front_stall = 0
    for line in samples:
        if not line.startswith("{"):
            continue
        row = json.loads(line)
        if "total_s" in row:
            result["overall"] = row
            if paints and arrivals and "trailing_gap_ms" in row:
                last_paint = max(paints.values())
                last_arrival = max(v[0] for v in arrivals.values())
                result["trailing_arrival_gap_ms"] = max(0, last_paint + row["trailing_gap_ms"] - last_arrival)
            continue
        if "elapsed_s" not in row or "frames" not in row:
            continue
        vis = row.get("visibility", {})
        desktop = vis.get("desktop", {})
        group = ("asleep" if vis.get("display_asleep") else
                 "unknown" if not desktop else
                 "offscreen" if not desktop.get("onscreen") else
                 "front" if desktop.get("front") else "background")
        paired &= (group == "front" and desktop.get("hidden") is False and
                   vis.get("display_asleep") is False and vis.get("editor", {}).get("front") is False)
        key = group if group == previous else "transition"
        if key == "front":
            longest_front_stall = max(longest_front_stall, row.get("ms_since_paint", 0))
        info = groups.setdefault(key, dict(seconds=0, paints=0, zero_intervals=0))
        delta = row["elapsed_s"] - last
        if key == "front" and delta >= 1:
            intervals.append(row["frames"] / delta)
        if delta > 0:
            info["seconds"] = round(info["seconds"] + delta, 2)
            info["paints"] += row["frames"]
            info["zero_intervals"] += int(row["frames"] == 0)
            info["fps"] = round(info["paints"] / info["seconds"], 2)
        previous, last = group, row["elapsed_s"]
    if groups:
        result["sampled_intervals"] = groups
        result["mags_front_unity_background"] = paired
        result["slowest_front_interval_fps"] = round(min(intervals), 2) if intervals else None
        result["longest_sampled_front_stall_ms"] = longest_front_stall
    return result


def flow_errors(report, limit_ms=12000):
    """Continuity gate only. This does not set the editor frame-rate target."""
    errors = []
    scene = report.get("scene", {})
    if report.get("invalid_timestamps_or_rows") or scene.get("matched", 0) < 2:
        errors.append("not enough valid Scene samples")
    if (scene.get("max_arrival_gap_ms") or 0) > limit_ms:
        errors.append("binary stream interrupted")
    if report.get("longest_sampled_front_stall_ms", 0) > limit_ms:
        errors.append("stale foreground paint")
    if "overall" not in report:
        errors.append("missing final observation")
    elif report.get("trailing_arrival_gap_ms", limit_ms + 1) > limit_ms:
        errors.append("stream ended early")
    return errors


def target_errors(report, fps=30):
    """Require real 720p Scene trace pairs and the whole observed interval."""
    errors = flow_errors(report)
    if "resolutions" in report and report["resolutions"] != ["1280x720"]:
        errors.append("requires 1280x720 throughout")
    scene = report.get("scene", {})
    total = report.get("overall", {})
    if not report.get("mags_front_unity_background") or "game" in report:
        errors.append("requires foreground Scene with Unity in the background")
    if total.get("total_s", 0) < 30 or not report.get("slowest_front_interval_fps"):
        errors.append("requires at least 30 seconds and a stable foreground interval")
    matching = min(scene.get("matched", 0), total.get("frames", 0))
    if matching < fps * total.get("total_s", 0) or scene.get("matched") != scene.get("paints"):
        errors.append("insufficient matched unique Scene paints")
    if (report.get("slowest_front_interval_fps") or 0) < fps:
        errors.append("foreground interval below target")
    return errors


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("--samples", type=Path)
    parser.add_argument("--require-flow", action="store_true",
                        help="Fail for stale foreground paints or a long interruption of the binary stream")
    parser.add_argument("--require-scene-30", action="store_true",
                        help="Require 30 unique Scene paints/s overall and per steady foreground interval")
    args = parser.parse_args()
    with args.trace.open() as trace:
        rows = args.samples.read_text().splitlines() if args.samples else []
        report = summarize(trace, rows)
        print(json.dumps(report, indent=2))
        if args.require_scene_30 and target_errors(report):
            parser.exit(1, ", ".join(target_errors(report)) + "\n")
        if args.require_flow and flow_errors(report):
            parser.exit(1, ", ".join(flow_errors(report)) + "\n")
