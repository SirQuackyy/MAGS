#!/usr/bin/env python3
"""Gate continuous Scene motion on new, changed, actually painted Unity responses."""
import argparse
from bisect import bisect_left
import json
import math
from pathlib import Path
import re

PHASES = {
    'translate': 'MAGS_PROPOSAL 1 0', 'rotate': 'MAGS_PROPOSAL 2 1',
    'orbit': 'MAGS_MOTION Orbit 0', 'pan': 'MAGS_MOTION Pan 0',
    'look': 'MAGS_MOTION Look 0', 'fly': 'MAGS_MOTION Look 0',
    'docked': 'MAGS_MOTION Orbit 0',
}


def rolling_stats(stamps, begin, end):
    """Count all integer-ms half-open windows, including both valid endpoints."""
    if end-begin < 1000 or any(b < a for a, b in zip(stamps, stamps[1:])):
        raise ValueError("need a full second of ordered paint timestamps")
    # A frame enters a moving [t, t+1000) window at t=frame-999 and
    # leaves at t=frame+1. Integrate constant-count runs between these edges.
    stop = end-999
    edges = {begin, stop}
    for stamp in stamps:
        for edge in (stamp-999, stamp+1):
            if begin < edge < stop:
                edges.add(edge)
    edges = sorted(edges)
    floor, worst, misses = len(stamps)+1, None, 0
    for at, following in zip(edges, edges[1:]):
        count = bisect_left(stamps, at+1000)-bisect_left(stamps, at)
        if count < floor:
            floor, worst = count, at-begin
        if count < 30:
            misses += following-at
    return dict(min_rolling_1s=floor, slowest_start_ms=worst,
                below_30_windows=misses, rolling_windows=stop-begin)


def rolling_floor(stamps, begin, end):
    return rolling_stats(stamps, begin, end)['min_rolling_1s']


def widest_gap(stamps, start, end):
    """Longest interval inside the given range without a sample at this stage."""
    span = [start, *(t for t in sorted(stamps) if start < t < end), end]
    return max(b-a for a, b in zip(span, span[1:]))


def percentile(items, p):
    return sorted(items)[math.ceil(len(items)*p/100)-1] if items else None


def frame_spacing(times):
    """Report adjacent changed images separately from initial input latency."""
    intervals = [b-a for a, b in zip(times, times[1:])]
    return dict(inter_frame_samples=len(intervals),
                p95_inter_frame_ms=percentile(intervals, 95),
                p99_inter_frame_ms=percentile(intervals, 99),
                worst_inter_frame_ms=max(intervals, default=None),
                inter_frame_over_budget=sum(ms*30 > 1000 for ms in intervals),
                inter_frame_over_50ms=sum(ms > 50 for ms in intervals))


def measure(log, *, timeline=False):
    def records(pattern):
        return re.findall('^MAGS_' + pattern + '$', log, re.M)

    pixels = {int(s): (int(a), h) for s, a, h in records(r'PIXELS 0 (\d+) (\d+) (\d+)')}
    views = {tuple(map(int, line)) for line in records(r'VIEW 0 (\d+) (\d+) (\d+)')}
    rx = {int(s): (int(t), int(at), int(drop)) for s, t, at, drop in
          records(r'RX scene (\d+) (\d+) (\d+) \d+ (\d+)')}
    frames = {}
    for s, t in records(r'FRAME (\d+) \d+ (\d+)'):
        frames.setdefault(int(s), int(t))
    exact = {int(seq): flag == '1' for seq, flag in records(r'DELTA 0 (\d+) ([01])')}
    docked = {int(s) for s, w, h in records(r'DOCK lighting (\d+) ([.\d]+) ([.\d]+)')
              if float(w) > 0 and float(h) > 0}
    changed = []
    prev = None
    last_ack = 0
    for seq, painted in frames.items():
        ack, fingerprint = pixels.get(seq, (0, None))
        if (seq in rx and last_ack < ack <= rx[seq][0] <= rx[seq][1] <= painted
                and (seq, ack, painted) in views and prev is not None
                and fingerprint and (exact.get(seq, False) if exact else fingerprint != prev)):
            changed.append((painted, ack, seq))
        prev = fingerprint
        last_ack = max(last_ack, ack)

    specs = PHASES.copy()
    handles = 'MAGS_SWEEP_HANDLES' in log
    lighting = 'MAGS_SWEEP_LIGHTING' in log
    if handles:
        items = list(PHASES.items())
        items.insert(2, ('scale', 'MAGS_PROPOSAL 3 0'))
        specs = dict(items)
    phases = {}
    for phase, prefix in specs.items():
        starts = records(r'SWEEP_BEGIN ' + phase + r' (\d+)')
        stops = records(r'SWEEP_END ' + phase + r' (\d+)')
        if len(starts) != 1 or len(stops) != 1:
            continue
        begin, end = int(starts[0]), int(stops[0])
        if end - begin < 8000:
            continue
        events = {int(t) for t in re.findall('^' + prefix + r' (\d+)$', log, re.M)
                  if begin <= int(t) < end}
        matched = [(t, a, seq) for t, a, seq in changed if a in events and t < end
                   and ((not lighting and phase != 'docked') or seq in docked)]
        times = [t for t, _, _ in matched]
        span = [begin, *times, end]
        packets = [(t, at, d) for t, at, d in rx.values() if begin <= t < end]
        transport = [d for _, _, d in packets]
        gaps = [y-x for x, y in zip(span, span[1:])]
        peak = gaps.index(max(gaps))
        left, right = span[peak:peak+2]
        samples = {
            'input': events,
            'capture': [t for t, _, _ in packets],
            'receipt': [at for _, at, _ in packets],
            'paint': [t for t in frames.values() if begin <= t < end],
        }
        phases[phase] = {
            'seconds': (end-begin)/1000, 'inputs': len(events), 'received': len(transport),
            'first_paints': sum(begin <= t < end for t in frames.values()),
            'changed': len(matched), 'fps': round(1000*len(times)/(end-begin), 2),
            **rolling_stats(times, begin, end),
            **frame_spacing(times),
            'max_gap_start_ms': left-begin,
            'longest_silence_inside_gap_ms': {
                stage: widest_gap(stamps, left, right) for stage, stamps in samples.items()
            },
            'p95_frame_age_ms': percentile([t-rx[seq][0] for t, _, seq in matched], 95),
            **({'times': [t-begin for t in times]} if timeline else {}),
            'first_ms': times[0]-begin if times else None,
            'max_gap_ms': max(gaps),
            'p95_gap_ms': percentile(gaps, 95),
            'gaps_over_50ms': sum(ms > 50 for ms in gaps),
            'gaps_over_100ms': sum(ms > 100 for ms in gaps),
            'p95_input_ms': percentile([t-a for t, a, _ in matched], 95),
            'producer_drops': max(transport)-min(transport) if transport else None,
        }
    timed_receipts = records(r'RECEIPT "(\w+)" ok=(\w+) ms=(\d+)')
    receipts = [(op, ok) for op, ok, _ in timed_receipts]
    writes = [op for op, _ in receipts if op != 'snapshot']
    # Clicking an already-selected row deliberately sends no selection command.
    if writes and writes[0] == 'select':
        writes.pop(0)
    expected = ['begin', 'commit', 'undo', 'begin', 'cancel']
    if handles:
        expected.extend(['begin', 'cancel'])
    from_press = 'MAGS_SWEEP_IMMEDIATE' in log
    restored = (not (exact and set(exact) != set(frames))
                and records(r'SWEEP_RESTORED (\w+)') == list(specs)
                and records(r'SWEEP_COMPLETE') == ['MAGS_SWEEP_COMPLETE']
                and 'MAGS_SWEEP_ABORT' not in log and 'interruption=' not in log
                and len(records(r'CAMERA stream=0 connected')) == 1
                and not records(r'CAMERA stream=\d+ unavailable.*')
                and all(ok == 'true' for _, ok in receipts)
                and writes == expected
                and records(r'SWEEP_READY (\w+) drag=.* clean=true active=true') == list(specs)
                and bool(docked))
    sizes = records(r'RESOLUTION (.*)')
    resolution = {"0 1280 720": "1280x720", "0 960 540": "960x540"}.get(
        sizes[0] if len(sizes) == 1 else None)
    return {
        'resolution': resolution or ('legacy' if not sizes else 'invalid'),
        'phases': phases, 'restored': restored, 'handles': handles, 'lighting': lighting,
        'exact_pixels': bool(exact), 'from_press': from_press,
        'edit_receipts': [dict(action=op, ok=ok == 'true', elapsed_ms=int(ms))
                          for op, ok, ms in timed_receipts if op not in ('select', 'snapshot')],
        'pass': restored and len(phases) == len(specs) and (not sizes or resolution == '1280x720')
                and (not from_press or bool(exact))
                and all(v['min_rolling_1s'] >= 30 and v['fps'] >= 30 for v in phases.values()),
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('log', type=Path)
    result = measure(parser.parse_args().log.read_text())
    print(json.dumps(result, indent=2))
    raise SystemExit(0 if result['pass'] else 1)
