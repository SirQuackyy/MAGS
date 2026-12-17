"""Correlate window gestures with outgoing look+translation and Unity frame replies."""
import json
import math
from pathlib import Path
import sys

from review_inputs import need

STEPS = ("rmb w look-ne d look-sw up-w look-ne s look-sw up-d look-ne a look-sw "
         "up-s look-ne w look-sw up-a look-ne mouse-up key-up finish").split()
AXES = (None,0,1,1,9,9,8,8,12,12,4,4,6,6,2,2,3,3,1,1,None,None)


def verify(text):
    states, packets, frames = [], [], {}
    for line in text.splitlines():
        if line.startswith("MAGS_FLY_GUARD "):
            states.append(json.loads(line.split(" ",1)[1]))
        elif line.startswith("MAGS_FLY_PACKET "):
            _, stream, sent, mode, axes, dx, dy = line.split()
            packets.append((len(states)-1, int(stream), int(sent), mode, int(axes), float(dx), float(dy)))
        elif line.startswith("MAGS_PIXELS "):
            _, stream, seq, ack, fingerprint = line.split()
            frames[int(stream),int(seq)] = (int(ack), int(fingerprint))
    need(text.splitlines().count("MAGS_FLY_GUARD_DONE") == 1 and "MAGS_FLY_FAILED" not in text
         and "MAGS_RECEIPT" not in text, "Incomplete run or unexpected edit")
    need([row["step"] for row in states] == STEPS and
         [row["axes"] for row in states] == list(AXES), "Missed or stuck flight input")
    stream = states[0]["stream"]
    for i, row in enumerate(states):
        need(row["stream"] == stream and row["tool"] == states[0]["tool"] and row["text"] is False
             and row["ack"] == frames[stream,row["seq"]][0], "Owner, tool, focus or returned frame changed")
        if i:
            need(row["seq"] > states[i-1]["seq"] and row["ack"] >= states[i-1]["ack"], "Stale frame")
    expected = [i for i,step in enumerate(STEPS) if step.startswith("look-")]
    need([p[0] for p in packets] == expected, "Combined packets missing, duplicated or late")
    for i, source, sent, mode, axes, dx, dy in packets:
        sign = 1 if STEPS[i] == "look-ne" else -1
        need(source == stream and mode == "Look" and axes == AXES[i] and
             all(math.isfinite(v) and 0 < sign*v < 1 for v in (dx,dy)), "Mouse look lost translation or direction")
        a, b = states[i:i+2]
        need(a["ack"] < sent <= b["ack"], "Unity did not acknowledge the combined update")
        need(frames[stream,a["seq"]][1] != frames[stream,b["seq"]][1], "No changed preview pixels")
    need(states[-2]["ack"] == states[-1]["ack"], "Motion continued after releasing right mouse")
    return dict(observations=len(states), combinedPackets=len(packets), masks=[p[4] for p in packets])


if __name__ == "__main__":
    print(json.dumps(verify(Path(sys.argv[1]).read_text())))
