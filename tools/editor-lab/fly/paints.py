"""Report changed GPUI paints for one lab flight with the byte-comparison hook.

This is complementary to flight.py. It measures the main window's GPUI paint
callbacks. A callback is not a physical display timestamp.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path


def require(value, reason):
    if not value:
        raise ValueError(reason)


def percentile95(values):
    return sorted(values)[math.ceil(.95 * len(values)) - 1] if values else None


def minimum_second(times, begin, end):
    """Count [start, start + 1 s) for every possible integer millisecond start."""
    if end - begin < 1000:
        return None
    counts = Counter(times)
    count = lowest = sum(counts[t] for t in range(begin, begin + 1000))
    for t in range(begin, end - 1000):
        count += counts[t + 1000] - counts[t]
        lowest = min(lowest, count)
    return lowest


def report(text):
    frames, changed, replies, phases = {}, {}, {}, {}
    streams = set()
    active = None
    complete = False
    for line in text.splitlines():
        if not line.startswith("MAGS_"):
            continue
        key, *args = line.split()
        require(key != "MAGS_FLIGHT_ABORT", "Interrupted replay")
        if key == "MAGS_FRAME":
            seq, age, stamp = map(int, args)
            require(seq >= 0 and age >= 0, "Invalid frame")
            if seq not in frames:
                require(not frames or (seq > next(reversed(frames)) and stamp >= frames[next(reversed(frames))][0]),
                        "Reordered paint")
                frames[seq] = stamp, age
        elif key == "MAGS_DELTA":
            stream, seq, different = map(int, args)
            streams.add(stream)
            require(seq not in changed and different in (0, 1), "Invalid image evidence")
            changed[seq] = different
        elif key == "MAGS_VIEW":
            stream, seq, sample, stamp = map(int, args)
            streams.add(stream)
            require(stamp >= sample and seq not in replies, "Invalid motion acknowledgement")
            replies[seq] = stamp - sample
        elif key == "MAGS_FLIGHT_BEGIN":
            require(not active and not complete and args[0] not in phases, "Overlapping phase")
            active, begin = args[0], int(args[1])
        elif key == "MAGS_FLIGHT_END":
            end = int(args[1])
            require(args[0] == active and 0 < end - begin < 60000, "Inconsistent phase duration")
            phases[active] = begin, end
            active = None
        elif key == "MAGS_FLIGHT_DONE":
            require(not active and not complete, "Invalid completion")
            complete = True
    require(complete and len(streams) == 1 and frames.keys() == changed.keys(), "Missing comparable paint evidence")
    require(list(phases) == ["forward", "diagonal", "strafe", "back", "left", "opposed", "forward-again",
                             "right-up", "keys-up", "escape", "text"], "Unexpected phase order")
    require(all(x[1] <= y[0] for x, y in zip(phases.values(), list(phases.values())[1:])), "Overlapping phases")
    phases["held"] = phases["forward"][0], phases["forward-again"][1]
    result = {}
    for name, (start, stop) in phases.items():
        span = stop - start
        require(0 < span <= 120000, "Invalid measurement range")
        ids = [n for n, (date, _) in frames.items() if start <= date < stop]
        require(ids, "No frames painted during " + name)
        times = [frames[i][0] for i in ids if changed[i]]
        gaps = [b - a for a, b in zip([start, *times], [*times, stop])]
        result[name] = dict(ms=span, paints=len(ids), changed=len(times),
                            fps=round(len(ids) * 1000 / span, 2),
                            changed_fps=round(len(times) * 1000 / span, 2),
                            min_rolling_second=minimum_second(times, start, stop),
                            p95_frame_age_ms=percentile95([frames[i][1] for i in ids]),
                            p95_motion_to_paint_ms=percentile95([replies[i] for i in ids if i in replies]),
                            dropped_sequence_numbers=ids[-1] - ids[0] + 1 - len(ids),
                            longest_change_gap_ms=max(gaps))
    return result


def sustained_motion(paints, target_fps):
    # Release and wrong-focus phases should be still. Opposed keys cancel
    # translation, but the mouse continues to rotate during that phase.
    moving = ("forward", "diagonal", "strafe", "back", "left", "opposed", "forward-again", "held")
    rates = {phase: paints[phase]["min_rolling_second"] for phase in moving}
    passed = all(rate is not None and rate >= target_fps for rate in rates.values())
    return dict(target_fps=target_fps, rolling_second_floors=rates, passed=passed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--minimum-fps", type=int, help="Require this many changed paints in every rolling second of motion")
    args = parser.parse_args()
    if args.minimum_fps is not None and args.minimum_fps < 1:
        parser.error("--minimum-fps must be positive")
    paints = report(args.log.read_text())
    if args.minimum_fps is None:
        print(json.dumps(paints, indent=2))
    else:
        acceptance = sustained_motion(paints, args.minimum_fps)
        print(json.dumps(dict(acceptance=acceptance, phases=paints), indent=2))
        raise SystemExit(0 if acceptance["passed"] else 1)
