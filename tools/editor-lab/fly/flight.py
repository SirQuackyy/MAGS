"""Cross-check a single GPUI MAGS_CHECK_INPUT=flight log against observed Editor poses.

Only a stopped, hash-verified capture can produce final evidence. --live is a
provisional read of complete, flushed observations while the recorder is running.
The measured counts refer to Editor updates, not displayed frames per second.
"""
import argparse
import json
import math
from pathlib import Path
import sys

import check
from check import need

# Keys physically down at the phase boundary; the last four phases must
# explicitly give up navigation even when W is still physically held.
STAGES = (
    ("forward", 1, 1400), ("diagonal", 9, 1800), ("strafe", 8, 1250),
    ("back", 4, 1200), ("left", 2, 1200), ("opposed", 5, 1000),
    ("forward-again", 1, 1150), ("right-up", 1, 900), ("keys-up", 0, 600),
    ("escape", 1, 650), ("text", 1, 650),
)
RELEASE = {"right-up", "keys-up", "escape", "text"}
SETTLE_MS = 200
END_MARGIN_MS = 40


def parse(text):
    phases, sent, streams = [], set(), set()
    current = previous = None
    done = False
    multiplier = 1
    for line in text.splitlines():
        if line.lstrip().startswith("MAGS_FLIGHT_DURATION"):
            need(line == "MAGS_FLIGHT_DURATION 4" and multiplier == 1 and not phases and current is None,
                 "Expected a single exact duration marker before the first phase")
            multiplier = 4
            continue
        if line.startswith(("MAGS_FLIGHT_ABORT", "MAGS_INPUT_TIMEOUT", "MAGS_RECEIPT")):
            raise RuntimeError("Aborted replay or unexpected scene command")
        if line.startswith("MAGS_MOTION "):
            tag, gesture, stream, stamp = line.split()
            need(gesture == "Look" and not done, "Unexpected navigation gesture")
            streams.add(int(stream))
            sent.add(int(stamp))
            continue
        if not line.startswith("MAGS_FLIGHT_"):
            continue
        fields = line.split()
        kind = fields[0]
        need(not done, "Duplicate replay")
        if kind == "MAGS_FLIGHT_DONE":
            need(len(fields) == 1 and current is None and len(phases) == len(STAGES), "Incomplete replay")
            done = True
            continue
        need(len(phases) < len(STAGES), "Unexpected phase")
        stage, mask, ms = STAGES[len(phases)]
        factor = multiplier if stage not in RELEASE else 1
        ms *= factor
        need(fields[1] == stage, f"{stage}: incorrect phase order")
        t = int(fields[2])
        if kind == "MAGS_FLIGHT_BEGIN":
            need(current is None and len(fields) == 4 and int(fields[3]) == mask and
                 (not phases or 0 <= t - phases[-1]["end"] <= 500), f"{stage}: invalid start or key mask")
            current = dict(name=stage, begin=t, mask=mask, frames=[], factor=factor)
        elif kind == "MAGS_FLIGHT_FRAME":
            need(current is not None and len(fields) == 7, f"{stage}: orphaned frame")
            seq, capture, ack, axes = map(int, fields[3:])
            need(t >= current["begin"] and axes == (0 if stage in RELEASE else mask)
                 and 0 <= t - capture < 500 and 0 <= ack <= t, f"{stage}: wrong input owner or stale GPUI image")
            need(previous is None or all(a >= b for a, b in zip((t, seq, capture, ack), previous)),
                 f"{stage}: regressing GPUI trace")
            previous = (t, seq, capture, ack)
            current["frames"].append(previous)
        elif kind == "MAGS_FLIGHT_END":
            need(current is not None and len(fields) == 3 and ms - 2 <= t - current["begin"] <= ms + 1000,
                 f"{stage}: wrong hold duration")
            frames = current["frames"]
            need(len(frames) >= 3 and len({f[1] for f in frames}) >= 3 and 0 <= t - frames[-1][0] <= 400,
                 f"{stage}: missing GPUI frame progression")
            if factor == 4:
                stamps = [current["begin"], *(f[0] for f in frames), t]
                need(max(b-a for a, b in zip(stamps, stamps[1:])) <= 400,
                     f"{stage}: incomplete sustained GPUI trace")
            current["end"] = t
            phases.append(current)
            current = None
        else:
            raise RuntimeError("Unknown flight receipt")
    need(done and len(streams) == 1 and sent, "Missing completion or multiple camera streams")
    return phases, sent


def theta(q, old):
    # q and -q describe the same rotation. For unit quaternions the shorter
    # chord is twice the sine of one quarter of the physical angular change.
    chord = min(math.dist(q, old), math.dist(q, [-v for v in old]))
    return math.degrees(4 * math.asin(min(1, chord / 2)))


def phase_stats(phase, rows, sent):
    stage, mask = phase["name"], phase["mask"]
    begin, end = phase["begin"] + SETTLE_MS, phase["end"] - END_MARGIN_MS
    settled = [r for r in rows if begin <= r["utcMs"] <= end]
    need(len(settled) >= 5 and settled[0]["utcMs"] - begin <= 140 and end - settled[-1]["utcMs"] <= 140,
         f"{stage}: insufficient observed hold coverage")
    frames = [f for f in phase["frames"] if begin <= f[0] <= phase["end"]]
    need(len(frames) >= 2 and frames[-1][1] > frames[0][1], f"{stage}: stalled GPUI image")
    moving = stage not in RELEASE
    direction = {1: (0, 1), 9: (1, 1), 8: (1, 0), 4: (0, -1), 2: (-1, 0), 5: (0, 0)}
    right, forward = direction[mask] if moving else (0, 0)
    distance = right_sum = forward_sum = degrees = 0.
    moved = rotated = both = 0
    # Keep the same temporal coverage in the 4x replay. Three bins alone
    # would permit long gaps in the middle of a 7.2-second diagonal hold.
    bins = [0] * (3 * phase["factor"])
    for old, row in zip(settled, settled[1:]):
        need(0 <= row["utcMs"] - old["utcMs"] <= 200, f"{stage}: camera observation gap")
        delta = math.dist(row["p"], old["p"])
        turn = theta(row["q"], old["q"])
        travel = delta > 1e-5
        rotation = turn > .001
        moved += travel
        rotated += rotation
        distance += delta
        degrees += turn
        if travel or rotation:
            need(row["ack"] in sent and row["ack"] > old["ack"] and
                 0 <= row["utcMs"] - row["ack"] <= 400, f"{stage}: motion did not match a new GPUI packet")
        if travel:
            x, z = check.travel_axes(row["p"], row["q"], old["p"])
            right_sum += x
            forward_sum += z
            # A single observed step can span multiple preview-clock ticks.
            need(right or forward, f"{stage}: movement continued after cancellation or with opposing keys")
            alignment = (right*x + forward*z) / (math.hypot(right, forward) * delta)
            need(alignment >= .97, f"{stage}: wrong local movement direction")
        if rotation:
            need(moving, f"{stage}: look continued after release")
            if travel:
                both += 1
            if travel or stage == "opposed":
                bins[min(len(bins)-1, (row["utcMs"]-begin)*len(bins) // (end-begin))] += 1
    width = phase["factor"]
    thirds = [sum(bins[i:i+width]) for i in range(0, len(bins), width)]
    acks = {f[3] for f in frames}
    if moving:
        need(len(acks) >= 2 and all(a in sent for a in acks), f"{stage}: GPUI camera acknowledgements stalled")
        need(degrees > 1 and min(bins) >= 2, f"{stage}: look was not sustained across the full hold")
        if right or forward:
            need(both >= 6 and both >= .55*moved and distance > .05, f"{stage}: translation and look were not sustained together")
    else:
        need(len(acks) == 1 and len({r["ack"] for r in settled}) == 1 and not moved and not rotated,
             f"{stage}: camera still receiving navigation")
    return dict(name=stage, heldMs=phase["end"]-phase["begin"], settledMs=end-begin,
                samples=len(settled), frameObservations=len(frames), acknowledgements=len(acks),
                moved=moved, turned=rotated, simultaneousUpdates=both, thirds=thirds,
                coverageBins=bins,
                forward=round(forward_sum, 5), right=round(right_sum, 5),
                distance=round(distance, 5), degrees=round(degrees, 3))


def validate_input(text):
    # Source check_flight changes W,A,S,D in that order, so a transition
    # between two axes can briefly include both presses before releasing one.
    expected = [(bit, down, mask) for bit, down, mask in (
        ("w", "true", 1), ("d", "true", 9), ("w", "false", 8), ("s", "true", 12),
        ("d", "false", 4), ("a", "true", 6), ("s", "false", 2), ("w", "true", 3),
        ("a", "false", 1), ("s", "true", 5), ("s", "false", 1),
        ("w", "true", 1), ("w", "true", 1))]
    actual = []
    for line in text.splitlines():
        if line.startswith("MAGS_FLY "):
            _, key, down, mask, boost = line.split()
            need(boost == "false", "Unexpected speed boost")
            actual.append((key, down, int(mask)))
    need(actual == expected, "Missing or repeated key down or release")


def join_frames(text, phases, rows):
    by_sequence = {row["seq"]: row for row in rows}
    pixels, received = {}, {}
    for line in text.splitlines():
        if line.startswith("MAGS_PIXELS "):
            _, stream, seq, ack, digest = line.split()
            need(int(seq) not in pixels, "Repeated image sequence")
            pixels[int(seq)] = (int(ack), int(digest))
        elif line.startswith("MAGS_RX scene "):
            _, _, seq, captured, *_ = line.split()
            need(int(seq) not in received, "Repeated camera receive")
            received[int(seq)] = int(captured)
    matches = 0
    for stage in phases:
        seen = set()
        for _, seq, captured, ack in stage["frames"]:
            pose = by_sequence.get(seq)
            need(pose is not None and (pose["utcMs"], pose["ack"]) == (captured, ack)
                 and received.get(seq) == captured and seq in pixels and pixels[seq][0] == ack,
                 f"{stage['name']}: GPUI frame did not match its captured Unity camera and image")
            seen.add(pixels[seq][1])
            matches += 1
        if stage["name"] not in RELEASE:
            need(len(seen) >= 3, f"{stage['name']}: no visual progression while turning")
    return matches


def diagnose(phase, rows):
    # Deliberately advisory. EditorApplication.update can be slower than
    # macOS's preview clock, so these aggregate intervals cannot pass the
    # high-density test or establish which individual renders overlapped.
    moving = phase["name"] not in RELEASE
    observed = [r for r in rows if phase["begin"] <= r["utcMs"] < phase["end"] and
                (r["ack"] >= phase["begin"] if moving else r["utcMs"] >= phase["begin"] + SETTLE_MS)]
    right = forward = 0.
    turns = both = moved = maximum = 0
    for a, b in zip(observed, observed[1:]):
        maximum = max(maximum, b["utcMs"] - a["utcMs"])
        x, z = check.travel_axes(b["p"], b["q"], a["p"])
        right += x
        forward += z
        travel = math.dist(a["p"], b["p"]) > 1e-5
        look = theta(a["q"], b["q"]) > .001
        both += travel and look
        turns += look
        moved += travel
    return dict(name=phase["name"], sampledIntervals=max(0, len(observed)-1), longestGapMs=maximum,
                moved=moved, turned=turns, overlappingIntervals=both, forward=round(forward, 3), right=round(right, 3))


def correlate(text, stream, history=False, diagnostic=False):
    phases, sent = parse(text)
    start, end = phases[0]["begin"], phases[-1]["end"]
    rows = []
    for number, line in enumerate(stream):
        need(number < check.MAX and len(line) <= 2048, "Oversized camera trace")
        if not line.endswith(b"\n"):
            break  # provisional tail only; final input already verified
        row = json.loads(line)
        if not start - 500 <= row["utcMs"] <= end:
            continue
        need(len(rows) < 30000 and row["dirty"] is False and row["orthographic"] is False,
             "Invalid fly camera or dirty scene")
        check.vector(row, "p", 3)
        need(abs(math.hypot(*check.vector(row, "q", 4))-1) <= 1e-4, "Invalid camera rotation")
        if rows:
            old = rows[-1]
            need(row["session"] == old["session"] and row["tick"] == old["tick"] + 1 and
                 all(row[k] >= old[k] for k in ("utcMs","elapsedMs","ack","seq")), "Interrupted camera session")
        rows.append(row)
    if diagnostic:
        return dict(scope="Editor-update diagnostic only; no individual frame or sustained-flight verdict",
                    stages=[diagnose(p, rows) for p in phases])
    joined = join_frames(text, phases, rows) if history else None
    stats = [phase_stats(p, rows, sent) for p in phases]
    return dict(transitionAllowanceMs=SETTLE_MS, endMarginMs=END_MARGIN_MS, stages=stats, joinedFrames=joined,
                durationMultiplier=phases[0]["factor"],
                activeHoldMs=sum(s["heldMs"] for s in stats if s["name"] not in RELEASE),
                simultaneousUpdates=sum(s["simultaneousUpdates"] for s in stats),
                scope="Hidden camera pose changes during GPUI holds, not displayed FPS")


def run(root, pid, log, live=False, diagnostic=False):
    need(log.is_file() and not log.is_symlink() and log.stat().st_size <= 24_000_000, "Unsafe or oversized GPUI log")
    facts = check.ready(root, pid) if live else check.verify(root, pid)
    text = log.read_text()
    validate_input(text)
    history = "history" in check.read(root, check.RECORD+"/lease.json")
    source_name = "history" if history else "samples"
    closed = "history-closed.json" if history else "closed.json"
    file = check.checked(root, check.RECORD + "/" + source_name + ".jsonl")
    need(file.is_file() and file.stat().st_nlink == 1 and file.stat().st_size <= check.MAX*512,
         "Unsafe or oversized capture")
    with file.open("rb") as source:
        result = correlate(text, source, history, diagnostic)
    if not live:
        need(check.digest(file) == check.read(root, check.RECORD+"/"+closed)["samplesHash"],
             "Capture changed during verification")
    result["provisional"] = live
    result["sceneUnchanged"] = None if live else facts["sceneUnchanged"]
    result["observation"] = source_name
    result["diagnosticOnly"] = diagnostic
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--diagnostic", action="store_true", help="coarse intervals only, never a sustained-flight verdict")
    args = parser.parse_args()
    try:
        print(json.dumps(run(args.lab.absolute(), args.pid, args.log, args.live, args.diagnostic), indent=2))
    except RuntimeError as exc:
        sys.exit(str(exc))
    except (ValueError, OSError, KeyError, TypeError, IndexError, OverflowError):
        sys.exit("Malformed or incomplete flight evidence.")
