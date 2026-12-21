"""Verify the optional event-frame extension of the existing North Pier split replay.

In the one-shot split runner include MAGS_PLAYTEST_FRAMES=str(editor.pid)
in the desktop's MAGS_CHECK_INPUT=play, MAGS_TRACE_STREAM=1 environment.
Capture the PID-scoped window on MAGS_EVENT_HOLD pair and stopped.
Run this script on the resulting input.log. No Editor or desktop actions.
"""
import json
import math
from pathlib import Path
import re
import sys

STAGES = ('pair', 'game', 'both', 'scene', 'restored', 'stopped')
SIDES = (0, 0, 1, 1)
SOLO = (None, 0, None, 1, None, None)


def need(condition, message):
    if not condition:
        raise ValueError(message)


def integer(n):
    return type(n) is int and n >= 0


def number(n):
    return type(n) in (float, int) and math.isfinite(n)


def one(lines, prefix):
    indices = [i for i, s in enumerate(lines) if s.startswith(prefix)]
    need(len(indices) == 1, 'missing or repeated ' + prefix)
    return indices[0]


def verify_packets(lines, source, source_index):
    down = one(lines, 'MAGS_GAME step=down ')
    up = one(lines, 'MAGS_GAME step=up ')
    enter = one(lines, 'MAGS_RECEIPT "enter" ')
    need(enter < down < one(lines, 'MAGS_INPUT before=down ') < source_index < up,
         'source is not linked to W down')
    live = re.search(r' capture=true game=Some\((\d+)\)$', lines[down])
    need(live is not None and source['event'] == 4 and integer(source['observed'])
         and integer(source['session']) and source['session'] >= 2,
         'missing captured W or reconnected Play session')
    game, scene = source['packets']
    need(game and scene and game['seq'] == int(live[1]) and game['seq'] != scene['seq']
         and game['stream'] == scene['stream'], 'wrong packet pair or different streams')
    linked = lines[enter+1:source_index]
    connected = [i for i, s in enumerate(linked) if s == f"MAGS_CAMERA stream={game['stream']} connected"]
    need(len(connected) == 1 and not any(x.startswith('MAGS_CAMERA stream=')
         for x in linked[connected[0]+1:]), 'missing or replaced stream owner')
    for surface, p in zip(('game', 'scene'), (game, scene)):
        need(all(integer(p[k]) for k in ('seq', 'stream', 'age', 'capture'))
             and p['held'] is False and p['age'] < 1000
             and p['capture'] + p['age'] == source['observed'], 'wrong age or retained capture')
        prefix = f"MAGS_RX {surface} {p['seq']} {p['capture']} "
        arrival = linked[one(linked[connected[0]:], prefix) + connected[0]]
        need(p['capture'] <= int(arrival.split()[4]) <= source['observed'],
             'packet had not arrived at the event')


def verify_review(trace):
    lines = trace.splitlines()
    rows = [(i, *s.split(' ', 1)) for i, s in enumerate(lines) if s.startswith('MAGS_EVENT_')]
    expected = ['SOURCE', 'RIGHT', 'RIGHT']
    for i in range(len(STAGES)):
        expected += ['FRAME', 'HOLD']
        if i < len(SIDES):
            expected.append('CLICK')
    need([r[1] for r in rows] == ['MAGS_EVENT_' + tag for tag in expected],
         'missing, failed, reordered or repeated review actions')
    source = json.loads(rows[0][2])
    verify_packets(lines, source, rows[0][0])
    need([r[2] for r in rows[1:3]] == ['3', '4']
         and one(lines, 'MAGS_INPUT before=event-row ') < rows[1][0]
         and rows[-3][0] < one(lines, 'MAGS_RECEIPT "pause" ')
         and rows[-2][0] > one(lines, 'MAGS_INPUT before=finish '),
         'selection or Stop boundaries changed')
    hashes = None
    last = source['observed']
    start = None
    n = 3
    widths = {}
    for i, stage in enumerate(STAGES):
        row = json.loads(rows[n][2])
        need(row['stage'] == rows[n+1][2] == stage and row['source'] == source
             and row['size'] == [160, 90] and integer(row['at']) and row['at'] > last,
             'event identity, frame metadata, time or size drift')
        solo = SOLO[i]
        need(row['enlarged'] == solo and (solo is None or integer(row['enlarged'])),
             'wrong enlarged side')
        stopped = stage == 'stopped'
        need(row['capture'] is False and row['playing'] is (not stopped)
             and row['events'] == (10 if stopped else 6) and integer(row['current'])
             and (row['current'] > source['session'] and row['liveGame'] is None if stopped
                  else row['current'] == source['session'] and integer(row['liveGame'])
                  and row['liveGame'] > source['packets'][0]['seq']),
             'review changed gameplay, lost its session, or retained live pixels after Stop')
        if hashes is None:
            hashes = row['hashes']
            need(len(hashes) == 2 and len(set(hashes)) == 2
                 and all(re.fullmatch('[0-9a-f]{64}', h) for h in hashes),
                 'missing or indistinguishable thumbnail pixels')
        need(row['hashes'] == hashes, 'recorded pixels changed')
        boxes = row['boxes']
        need(len(boxes) == 2, 'missing source bounds')
        for side, box in enumerate(boxes):
            if solo is not None and side != solo:
                need(box is None, 'covered source still claims a visible target')
                continue
            need(box and len(box) == 4 and all(number(c) for c in box)
                 and min(box) >= 0 and box[2] >= 40 and box[3] >= 20, 'empty card')
        if start is None:
            start = boxes
            need(boxes[0][0] + boxes[0][2] <= boxes[1][0], 'overlapping pair')
        if solo is None:
            need(all(abs(a-b) <= 1 for x, y in zip(start, boxes) for a, b in zip(x, y)),
                 'pair layout did not restore')
        else:
            need(boxes[solo][2] >= start[solo][2]*1.7, 'card did not enlarge')
        widths[stage] = [b[2] if b else None for b in boxes]
        last = row['at']
        n += 2
        if i < len(SIDES):
            click = json.loads(rows[n][2])
            x, y, w, h = boxes[SIDES[i]]
            need(click['stage'] == stage and integer(click['side']) and click['side'] == SIDES[i]
                 and number(click['x']) and number(click['y'])
                 and abs(click['x'] - x - w/2) <= .5 and abs(click['y'] - y - h/2) <= .5
                 and integer(click['down']) and integer(click['up']) and click['down'] > last
                 and 75 <= click['up'] - click['down'] <= 2000, 'click missed its painted card')
            last = click['up']
            n += 1
    return dict(event=source, hashes=hashes, widths=widths, clicks=len(SIDES), retainedAfterStop=True)


def check(trace):
    from check_split import check as split
    original = split(trace)
    need(original['ruler'] == [1, 2, 1, 2], 'missing initial event ruler clicks')
    return dict(split=original, review=verify_review(trace))


if __name__ == '__main__':
    import argparse
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('log', type=Path)
    path = parser.parse_args().log
    need(path.is_file() and not path.is_symlink() and path.stat().st_size <= 64*2**20, 'unexpected log')
    print(json.dumps(check(path.read_text()), indent=2, allow_nan=False))
