"""Validate the observed native split Playtest sequence, without sending commands."""
import json
import re
from pathlib import Path
from frame_report import summarize
from check_motion import frame_spacing, percentile, rolling_stats


def joint_rates(lines):
    """Measure each stream between the paints nearest the scripted input boundaries.

    Split uses wire 2. This measures first paints and cannot establish input to
    changed-pixel latency. Identity includes capture time across reloads.
    """
    arrivals, paints, markers = {}, {}, {}
    last_paint = None
    for line in lines:
        fields = line.split()
        if not fields:
            continue
        if fields[0] == 'MAGS_RX':
            _, surface, seq, captured, received, _, _ = fields
            arrivals[(surface, int(seq), int(captured))] = int(received)
        elif fields[0] in ('MAGS_FRAME', 'MAGS_GAME_FRAME'):
            _, seq, age, stamp = fields
            last_paint = int(stamp)
            surface = 'scene' if fields[0] == 'MAGS_FRAME' else 'game'
            key = (surface, int(seq), last_paint - int(age))
            if key in arrivals and arrivals[key] <= last_paint:
                paints.setdefault(key, last_paint)
        elif fields[0] == 'MAGS_GAME' and last_paint is not None:
            markers.setdefault(fields[1].split('=', 1)[1], last_paint)
    results = {}
    for name, first, last in [('unpaused', 'activate', 'ctrl-shift-p'),
                              ('focused', 'letterbox', 'ctrl-shift-p'),
                              ('movement', 'down', 'up')]:
        begin, end = markers.get(first), markers.get(last)
        if begin is None or end is None or end - begin < 1000:
            raise ValueError('missing full second of joint Play evidence')
        surfaces = {}
        for surface in ('scene', 'game'):
            frames = [(t, t-key[2]) for key, t in paints.items()
                      if key[0] == surface and begin <= t < end]
            if not frames:
                raise ValueError('missing ' + surface + ' paints during ' + name)
            times = [t for t, _ in frames]
            span = [begin, *times, end]
            surfaces[surface] = dict(duration_ms=end-begin, matched=len(times),
                first_ms=times[0]-begin, trailing_ms=end-times[-1],
                max_gap_ms=max(b-a for a, b in zip(span, span[1:])),
                fps=round(len(times)*1000/(end-begin), 2),
                p95_age_ms=percentile([age for _, age in frames], 95),
                **rolling_stats(times, begin, end), **frame_spacing(times))
        results[name] = surfaces
    return results


def rolling_targets(results):
    """Score the Scene and secondary Game together over each named interval."""
    targets = dict(scene=30, game=15)
    return dict(fps=targets, phases={
        phase: all(surfaces[view]["min_rolling_1s"] >= fps for view, fps in targets.items())
        for phase, surfaces in results.items()
    })


def play_receipts(receipts):
    """Only the initial selection is optional. All play controls occur once."""
    start = 1 if receipts and receipts[0][0] == 'select' else 0
    controls = receipts[start:]
    if [r[0] for r in controls] != ['enter', 'pause', 'step', 'resume', 'exit']:
        raise ValueError('missing or duplicated Unity control')
    return dict(controls)



def ruler_selection(lines):
    changes = [s for s in lines if s.startswith("MAGS_RULER ")]
    if not changes:
        return None  # Earlier fixtures inspected rows only.
    if changes != ["MAGS_RULER click 1", "MAGS_RULER right 2",
                   "MAGS_RULER left 1", "MAGS_RULER right 2"]:
        raise ValueError("ruler click or event navigation missed its intended entry")
    return [1, 2, 1, 2]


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
    controls = play_receipts(receipts)
    if len([r for r in lines if r.startswith("MAGS_INPUT before=finish ") and "dirty=false" in r]) != 1:
        raise ValueError("missing clean finish")
    report = summarize(lines)
    if report["invalid_timestamps_or_rows"] or any(report.get(k, {}).get("matched", 0) < 2 for k in ("scene","game")):
        raise ValueError("missing joint socket and paint evidence")
    rates = joint_rates(lines)
    return dict(receipts_ms=controls, events=journal[-1][1], ruler=ruler_selection(lines),
                timings=report, rolling_targets=rolling_targets(rates), **rates)


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace", type=Path)
    print(json.dumps(check(parser.parse_args().trace.read_text()), indent=2))
