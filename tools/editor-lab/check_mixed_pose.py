"""Prove simultaneous movement in the nine MAGS_FLY_COMBINED holds.

Use fly/check.py prepare Lab --history, MagsFlyHistory.Observe, fly-guards
with MAGS_TRACE_STREAM=1 and MAGS_FLY_COMBINED=1, then fly/check.py stop.
Read the sealed history with this tool. No Unity calls, writes or retries.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

from fly import check
from fly.check import need

# These labels are sampled BEFORE the GPUI input event. A tick carrying a
# zero look delta may replace a packet's timestamp at either end of the socket.
STEPS = ("rmb w look-ne d look-sw up-w look-ne s look-sw up-d look-ne a "
         "look-sw up-s look-ne w look-sw up-a look-ne mouse-up key-up finish").split()
MASKS = (1, 9, 8, 12, 4, 6, 2, 3, 1)
KEYS = ("w", "d", "up-w", "s", "up-d", "a", "up-s", "w", "up-a")
AXES = (None, 0, *(m for m in MASKS for _ in range(2)), None, None)
LOOK = tuple(range(2, 19, 2))


def parse(text):
    states, turns, events, cameras, sizes = [], [], [], [], []
    pictures, received, paints, sent = {}, {}, {}, set()
    done = False
    for line in text.splitlines():
        fields = line.split()
        if not fields:
            continue
        tag = fields[0]
        need(tag not in ("MAGS_RECEIPT", "MAGS_FLY_FAILED", "MAGS_INPUT_TIMEOUT",
                         "MAGS_GAME_FRAME", "MAGS_FLIGHT_ABORT") and "panicked at" not in line,
             "Unexpected operation or aborted replay")
        if tag == "MAGS_CAMERA":
            cameras.append(line)
        elif tag == "MAGS_RESOLUTION":
            sizes.append(line)
        elif tag == "MAGS_PIXELS":
            stream, seq, ack, image = map(int, fields[1:])
            need(stream == 0 and len(pictures) < 4096 and seq > next(reversed(pictures), 0) and 0 <= image < 2**64,
                 "Repeated, reordered or foreign image")
            pictures[seq] = (ack, image)
        elif tag == "MAGS_RX":
            need(fields[1] == "scene", "Unexpected Game stream")
            seq, capture, at, elapsed, drops = map(int, fields[2:])
            need(seq in pictures and capture <= at and min(elapsed, drops) >= 0
                 and (not received or (seq > next(reversed(received))
                     and drops >= received[next(reversed(received))][2])),
                 "Missing image, duplicate receive or regressing drop counter")
            received[seq] = (capture, at, drops)
        elif tag == "MAGS_FRAME":
            seq, age, stamp = map(int, fields[1:])
            need(seq in received and stamp - age == received[seq][0] and stamp >= received[seq][1],
                 "Paint did not belong to the received image")
            paints.setdefault(seq, stamp)
        elif tag == "MAGS_MOTION":
            need(fields[1:3] == ["Look", "0"] and len(fields) == 4 and 2 <= len(states) <= 19 and not done,
                 "Unexpected camera input or motion after release")
            sent.add(int(fields[3]))
        elif tag == "MAGS_FLY":
            events.append((len(states)-1, fields[1:]))
        elif tag == "MAGS_FLY_GUARD":
            row = json.loads(line.split(" ", 1)[1])
            i = len(states)
            need(not done and i < len(STEPS) and row["step"] == STEPS[i] and row["text"] is False
                 and type(row["axes"]) is type(AXES[i]) and row["axes"] == AXES[i]
                 and all(type(row[k]) is int and row[k] >= 0 for k in ("stream", "tool", "seq", "ack"))
                 and row["stream"] == 0 and row["seq"] in received and row["ack"] == pictures[row["seq"]][0]
                 and (not states or (row["seq"] > states[-1]["seq"] and row["tool"] == states[0]["tool"])),
                 f"Unexpected flight state or frame at observation {i}")
            states.append(row)
        elif tag == "MAGS_FLY_PACKET":
            _, owner, stamp, kind, axes, dx, dy = fields
            i = len(states)-1
            need(i in LOOK and owner == "0" and kind == "Look" and int(axes) == AXES[i],
                 "Wrong stream, direction or packet order")
            dx, dy = float(dx), float(dy)
            sign = 1 if STEPS[i] == "look-ne" else -1
            need(all(math.isfinite(n) and .0005 <= n * sign <= .5 for n in (dx, dy))
                 and abs(dx / dy - 1.125) <= .002, "Look did not match the scripted right-drag")
            if turns:
                # The first move starts at the center and each subsequent
                # move traverses the full span between the two endpoints.
                need(abs(abs(dx)-2*turns[0][2]) < 1e-5 and abs(abs(dy)-2*turns[0][3]) < 1e-5,
                     "Changed right-drag extent")
            turns.append((i, int(stamp), dx, dy))
        elif tag == "MAGS_FLY_GUARD_DONE":
            need(not done and len(states) == len(STEPS) and len(fields) == 1, "Incomplete or duplicate run")
            done = True
    need(cameras == ["MAGS_CAMERA stream=0 connected"] and sizes in (
        ["MAGS_RESOLUTION 0 1280 720"], ["MAGS_RESOLUTION 0 960 540"]), "Missing camera or reconnect")
    need(done and tuple(t[0] for t in turns) == LOOK and states[1]["ack"] == 0,
         "Missing look input or non-idle start")
    expected = [(2*i+1, [key[-1], "false" if key.startswith("up-") else "true", str(mask), "false"])
                for i, (key, mask) in enumerate(zip(KEYS, MASKS))]
    need(events == expected, "Missing, repeated or boosted movement input")
    return states, turns, pictures, received, paints, sent


def orientation(q):
    x, y, z, w = (v / math.hypot(*q) for v in q)
    # Direction of Unity's local +Z, expressed as yaw and signed pitch.
    return (math.degrees(math.atan2(2*(w*y+x*z), 1-2*(x*x+y*y))),
            math.degrees(math.asin(max(-1., min(1., 2*(w*x-y*z))))))


def angular_error(a, b):
    chord = min(math.dist(a, b), math.dist(a, [-x for x in b]))
    return math.degrees(4 * math.asin(min(1., chord / 2)))


def wire(value):
    return math.copysign(math.floor(abs(value) * 16384 + .5), value) / 16384


def mixed_step(prev, row, packet):
    i, stamp, dx, dy = packet
    mask = AXES[i]
    ack = row["ack"]
    need(prev["ack"] < stamp <= ack <= row["utcMs"] <= stamp+250,
         f"Expired or missing mixed input for mask {mask}")
    yaw, pitch = orientation(prev["q"])
    yaw += wire(dx)*240
    pitch -= wire(dy)*140
    need(abs(pitch) < 89, "Pole clamp prevents an exact two-axis turn")
    y, p = math.radians(yaw)/2, math.radians(pitch)/2
    expected_q = [math.cos(y)*math.sin(p), math.sin(y)*math.cos(p),
                  -math.sin(y)*math.sin(p), math.cos(y)*math.cos(p)]
    need(angular_error(row["q"], expected_q) <= .005, f"Wrong or missing signed turn for mask {mask}")
    right, forward = check.travel_axes(row["p"], row["q"], prev["p"])
    # Default speed 100 * .04 m/s. Unity caps one navigation update at 50 ms,
    # normalizes diagonals, and moves in the NEW camera basis.
    x = int(bool(mask & 8)) - int(bool(mask & 2))
    z = int(bool(mask & 1)) - int(bool(mask & 4))
    projected = (right*x + forward*z) / math.hypot(x, z)
    distance = math.dist(row["p"], prev["p"])
    expected = .004 * min(50, ack-prev["ack"])
    residual = math.sqrt(max(0., distance*distance - projected*projected))
    need(abs(projected-expected) <= .0001 and residual <= .0001,
         f"Wrong local movement, speed or diagonal normalization for mask {mask}")
    return dict(mask=mask, seq=row["seq"], sentMs=stamp, ack=ack, captureLatencyMs=row["utcMs"]-stamp,
                coalesced=ack != stamp, yawDelta=wire(dx)*240, pitchDelta=-wire(dy)*140,
                right=round(right, 6), forward=round(forward, 6), distance=round(distance, 6))


def correlate(text, history):
    states, turns, pixels, received, paints, sent = parse(text)
    start, end = states[0]["seq"], states[-1]["seq"]
    t0, t1 = received[start][0], received[end][0]
    need(0 < t1-t0 <= 15000, "Invalid observation interval")
    rows = {}
    for raw in history:
        need(len(raw) <= 2048 and raw.endswith(b"\n"), "Partial or oversized history row")
        row = json.loads(raw)
        if not t0 <= row["utcMs"] <= t1:
            continue
        seq = row["seq"]
        need(len(rows) < 2048 and seq == start+len(rows) and row["dirty"] is False
             and row["orthographic"] is False and all(type(row[k]) is int and row[k] >= 0
                 for k in ("seq", "session", "tick", "utcMs", "ack", "observedMs"))
             and row["utcMs"] <= row["observedMs"] and row["ack"] <= row["utcMs"]
             and abs(math.hypot(*check.vector(row, "q", 4))-1) < 1e-4, "Missing or invalid pose")
        check.vector(row, "p", 3)
        if rows:
            old = rows[seq-1]
            need(row["session"] == old["session"] and row["tick"] == old["tick"]+1
                 and 0 <= row["utcMs"]-old["utcMs"] <= 250 and row["ack"] >= old["ack"],
                 "Interrupted, stalled or regressing pose history")
        rows[seq] = row
    need(len(rows) == end-start+1, "Missing first or last Unity pose")
    for seq, (capture, at, _) in received.items():
        if start <= seq <= end:
            need((capture, pixels[seq][0]) == (rows[seq]["utcMs"], rows[seq]["ack"])
                 and 0 <= at-capture < 500, "Pose, capture or acknowledgement mismatch")
    need(all(seq in received for seq in pixels if start <= seq <= end), "Incomplete image trace")
    mixed = {}
    for packet in turns:
        i, stamp, _, _ = packet
        a, b = states[i]["seq"], states[i+1]["seq"]
        need(stamp in sent and rows[a]["ack"] < stamp <= rows[b]["ack"]
             and 0 <= stamp-rows[a]["utcMs"] < 500, "Unacknowledged or stale mixed gesture")
        # Later zero-delta Look ticks can subsume the stamp. Require both
        # physical effects at the FIRST recorded crossing, never a later turn.
        seq = next(n for n in range(a+1, b+1) if rows[n]["ack"] >= stamp)
        # Navigate runs before Capture checks for a free buffer. A skipped
        # capture increments drops WITHOUT advancing seq, so two distinct
        # moves might otherwise look simultaneous in consecutive ring slots.
        # An unrelated readback drop in this narrow bracket is also ambiguous.
        left = next(n for n in range(seq-1, a-1, -1) if n in received)
        right = next(n for n in range(seq, b+1) if n in received)
        need(received[left][2] == received[right][2], "Drop across the combined pose boundary")
        mixed[seq] = mixed_step(rows[seq-1], rows[seq], packet)
        need(pixels[a][1] != pixels[b][1], "No visual progression during mixed movement")
        painted = [n for n in range(seq, b+1) if n in paints and pixels[n][1] != pixels[a][1]
                   and 0 <= paints[n]-rows[n]["utcMs"] < 500 and paints[n]-stamp < 500]
        need(painted, "No fresh painted result for mixed movement")
        mixed[seq]["paintedSeq"] = painted[0]
    for seq in range(start+1, end+1):
        old, row = rows[seq-1], rows[seq]
        if seq not in mixed:
            need(angular_error(row["q"], old["q"]) < .005, "Unattributed camera turn")
        if row["ack"] != old["ack"]:
            need(row["ack"] in sent and row["utcMs"]-row["ack"] <= 250
                 and seq <= states[-2]["seq"], "Stale, foreign or post-release motion")
        else:
            need(math.dist(old["p"], row["p"]) < .00001 and seq not in mixed,
                 "Camera moved without acknowledgement")
    return dict(simultaneous=len(mixed), session=rows[start]["session"], poses=len(rows),
                turns=list(mixed.values()), releaseStable=True,
                scope="Per-capture signed turns and movement at default fly speed. Frame rate measured separately.")


def run(root, pid, log):
    need(log.is_file() and not log.is_symlink() and log.stat().st_size <= 24_000_000, "Unsafe flight log")
    facts = check.verify(root, pid)
    need("history" in facts and facts["sceneUnchanged"] is True, "A closed per-capture history is required")
    record = check.read(root, check.RECORD + "/history-closed.json")
    path = check.checked(root, check.RECORD + "/history.jsonl")
    data = log.read_bytes()
    need(0 < len(data) <= 24_000_000, "Missing or oversized flight log")
    with path.open("rb") as stream:
        result = correlate(data.decode(), stream)
    need(check.digest(path) == record["samplesHash"] and check.read(root, check.RECORD + "/history-closed.json") == record
         and log.read_bytes() == data,
         "Camera evidence changed while verifying")
    result.update(historySha256=record["samplesHash"], logSha256=hashlib.sha256(data).hexdigest(),
                  sceneUnchanged=True, pid=pid)
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--log", type=Path, required=True)
    args = parser.parse_args()
    try:
        print(json.dumps(run(args.lab.absolute(), args.pid, args.log), indent=2))
    except RuntimeError as exc:
        sys.exit(str(exc))
    except (KeyError, TypeError, ValueError, OSError, IndexError, OverflowError):
        sys.exit("Incomplete or malformed flight evidence")
