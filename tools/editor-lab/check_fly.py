"""Validate in-window Scene camera input and release boundaries in the pier lab."""
import json
import re
import sys
from pathlib import Path


def check(log):
    def require(value, why):
        if not value:
            raise ValueError(why)
    events = re.findall(r'^MAGS_FLY_TEST before=([\w-]+) tab=Home drag=(\w+) tool=(\d+) dirty=false game=false ack=(\d+)$',log,re.M)
    steps = ("ctrl-1 alt-pan-view dolly-view fly-down w r t y shift-d up release-d a release-a s release-s q release-q "
             "e release-e zoom-view w fly-up wait up fly-down w escape fly-up up fly-down w prompt fly-up up ctrl-1 finish")
    require([e[0] for e in events]==steps.split(), "Missing event, scene write or unexpected Play transition")
    require(len({e[2] for e in events})==1, "A fly key changed the transform tool")
    require(all(e[1] == 'true' for e in events if e[0] in ('r', 't', 'y', 'shift-d')),
            "A tool shortcut ended the fly gesture")
    keys=re.findall(r'^MAGS_FLY (\w) (\w+) (\d+) (\w+)$',log,re.M)
    require([int(k[2]) for k in keys]==[1,9,8,0,2,0,4,0,16,0,32,0,1,1,1], "Movement state did not match key down and up")
    require(keys[1][3]=='true' and keys[2][3]=='false',"Boost did not clear")
    require([e[1] for e in events if e[0]=="fly-up"]==['true','false','false'], "Escape or focus loss failed to release")
    for a,b in [(22,23),(27,28),(32,35)]:
        require(all(e[1]=='false' and e[3]==events[a][3] for e in events[a:b+1]), "Motion continued after release")
    require(len({e[3] for e in events})>=14, "Missing camera responses")
    require("MAGS_RECEIPT" not in log, "Unexpected non-camera mutation")
    require(re.findall(r'^MAGS_MOTION (\w+)',log,re.M)[:3]==['Pan','Zoom','Look'], "Incorrect alternate gestures")
    print("Pan, dolly, look, six fly keys, tool lock, boost, mouse up, Escape and text focus passed")


def check_guards(log):
    """Each receipt is taken immediately before the named window event."""
    expected = [
        ("rmb", None), ("w", 0), ("shift-on", 1), ("shift-off", 65),
        ("repeat-w", 1), ("escape", 1), ("mouse-up", None),
        ("rmb", None), ("repeat-w", 0), ("key-up", 0), ("w", 0),
        ("prompt", 1), ("text-shift-on", None), ("text-shift-off", None),
        ("text-mouse-up", None), ("text-rmb", None), ("repeat-w", 0),
        ("key-up", 0), ("w", 0), ("mouse-up", 1), ("key-up", None), ("finish", None),
    ]
    entries = [json.loads(line.removeprefix("MAGS_FLY_GUARD ")) for line in log.splitlines()
               if line.startswith("MAGS_FLY_GUARD ")]
    if (len(entries) != len(expected) or log.splitlines().count("MAGS_FLY_GUARD_DONE") != 1
            or "MAGS_FLY_FAILED" in log or "MAGS_RECEIPT" in log):
        raise ValueError("Incomplete replay or unexpected non-camera operation")
    for i, (row, (step, axes)) in enumerate(zip(entries, expected)):
        if (not isinstance(row, dict) or row.get("step") != step
                or row.get("text") is not step.startswith("text-")
                or type(row.get("axes")) is not type(axes) or row.get("axes", -1) != axes
                or any(type(row.get(k)) is not int or row[k] < 0 for k in ("seq", "ack", "stream", "tool"))
                or row["stream"] != entries[0]["stream"] or row["tool"] != entries[0]["tool"]):
            raise ValueError(f"Wrong focus, owner, tool or axes before {step} at {i}")
        if i and (row["seq"] <= entries[i - 1]["seq"] or row["ack"] < entries[i - 1]["ack"]):
            raise ValueError("Stale camera response")
    # Allow one sampling interval for the last packet already on the socket.
    for start, stop in [(6, 10), (12, 18), (20, 21)]:
        if entries[start]["ack"] != entries[stop]["ack"]:
            raise ValueError("Movement continued after release or a repeat rearmed it")
    for i in [1, 2, 3, 4, 10, 18]:
        if entries[i + 1]["ack"] <= entries[i]["ack"]:
            raise ValueError("No acknowledged movement during held flight")
    down, up = "w true 1 false", "w false 0 false"
    if re.findall(r"^MAGS_FLY (.*)$", log, re.M) != [down, up, down, up, down]:
        raise ValueError("Repeat was treated as a fresh key press or release was missed")
    print("Standalone Shift, Escape, text focus, repeat suppression and fresh RMB flight passed")


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser()
    parser.add_argument("log", type=Path)
    parser.add_argument("--guards", action="store_true")
    args = parser.parse_args()
    (check_guards if args.guards else check)(args.log.read_text())
