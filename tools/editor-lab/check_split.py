"""Validate the observed native split Playtest sequence, without sending commands."""
import json
import re
from pathlib import Path
from frame_report import summarize


def check(trace):
    lines = trace.splitlines()
    if any(marker in trace for marker in ("MAGS_INPUT_GUARD", "MAGS_INPUT_TIMEOUT", "panicked at")):
        raise ValueError("fixture guard, timeout or panic")
    states = []
    journal = []
    receipts = []
    for line in lines:
        if line.startswith("MAGS_GAME step="):
            fields = dict(t.split("=", 1) for t in line.split()[1:])
            states.append((fields["step"], fields["playing"], fields["paused"], fields["capture"]))
        elif line.startswith("MAGS_JOURNAL step="):
            fields = dict(t.split("=", 1) for t in line.split()[1:])
            journal.append((fields["step"], int(fields["events"]), fields["detail"]))
        elif line.startswith("MAGS_RECEIPT "):
            match = re.fullmatch(r'MAGS_RECEIPT "([^"]+)" ok=true ms=(\d+)', line)
            if match is None:
                raise ValueError("failed or malformed acknowledgement")
            if match[1] != "snapshot":
                receipts.append((match[1], int(match[2])))
    steps = "ctrl-1 select ctrl-2 ctrl-p activate letterbox capture down up escape wait event-row ctrl-shift-p ctrl-alt-p ctrl-shift-p ctrl-p finish".split()
    if [s[0] for s in states] != steps or [j[0] for j in journal] != steps:
        raise ValueError("missing, reordered or duplicate input")
    for i, (step, playing, paused, captured) in enumerate(states):
        expected = (4 <= i < 16, i in (13, 14), step in ("down", "up", "escape"))
        if [str(flag).lower() for flag in expected] != [playing, paused, captured]:
            raise ValueError(f"unexpected Play, pause or capture state before {step}")
    if [j[1] for j in journal] != [0,0,0,0,2,2,2,3,4,5,6,6,6,7,8,9,10]:
        raise ValueError("missing or repeated journal events")
    if any(j[2] != ("true" if i >= 12 else "false") for i, j in enumerate(journal)):
        raise ValueError("event selection was not retained")
    if [r[0] for r in receipts] != ["enter", "pause", "step", "resume", "exit"]:
        raise ValueError("missing or duplicated Unity control")
    if len([r for r in lines if r.startswith("MAGS_INPUT before=finish ") and "dirty=false" in r]) != 1:
        raise ValueError("missing clean finish")
    report = summarize(lines)
    if report["invalid_timestamps_or_rows"] or any(report.get(k, {}).get("matched", 0) < 2 for k in ("scene","game")):
        raise ValueError("missing joint socket and paint evidence")
    return dict(receipts_ms=dict(receipts), events=journal[-1][1], timings=report)


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    print(json.dumps(check(parser.parse_args().trace.read_text()), indent=2))
