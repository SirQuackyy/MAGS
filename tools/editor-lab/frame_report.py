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
    for raw in trace:
        values = raw.split()
        if not values:
            continue
        try:
            if values[0] == "MAGS_RX":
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
    for line in samples:
        if not line.startswith("{"):
            continue
        row = json.loads(line)
        if "total_s" in row:
            result["overall"] = row
            continue
        if "elapsed_s" not in row or "frames" not in row:
            continue
        vis = row.get("visibility", {})
        desktop = vis.get("desktop", {})
        group = ("asleep" if vis.get("display_asleep") else
                 "unknown" if not desktop else
                 "offscreen" if not desktop.get("onscreen") else
                 "front" if desktop.get("front") else "background")
        key = group if group == previous else "transition"
        info = groups.setdefault(key, dict(seconds=0, paints=0, zero_intervals=0))
        delta = row["elapsed_s"] - last
        if delta > 0:
            info["seconds"] = round(info["seconds"] + delta, 2)
            info["paints"] += row["frames"]
            info["zero_intervals"] += int(row["frames"] == 0)
            info["fps"] = round(info["paints"] / info["seconds"], 2)
        previous, last = group, row["elapsed_s"]
    if groups:
        result["sampled_intervals"] = groups
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    parser.add_argument("--samples", type=Path)
    args = parser.parse_args()
    with args.trace.open() as trace:
        rows = args.samples.read_text().splitlines() if args.samples else []
        print(json.dumps(summarize(trace, rows), indent=2))
