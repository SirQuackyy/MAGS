"""Verify the optional disconnected Playtest replay. No native actions or picture files."""
import hashlib
import json
import math

from review_inputs import need

PREFIX = "MAGS_HISTORY_RELOAD "
STAGES = [
    ("lost", "left", 4, None, False),
    ("recorded", "left", 3, None, False),
    ("game", "enlarge", 3, 0, False),
    ("reload", "retry", 3, 0, True),
    ("still-lost", "right", 4, None, True),
    ("retained", "left", 3, None, True),
]


def digest(game):
    """Independent expectation at 160×90 in top-down BGRA, after 6:1 reduction."""
    bright, dark = (([22, 146, 238], [28, 34, 48]) if game else ([215, 124, 59], [56, 42, 28]))
    data = bytearray()
    for y in range(90):
        for x in range(160):
            if game:
                lit = 6 <= y < 11 and 9 <= x < 89 or 55 <= y < 74 and 25 <= x < 135
            else:
                lit = x == 80 or y == 45 or 10 <= y < 80 and (x // 20) % 2 == (y // 15) % 2
            data.extend(bright if lit else dark)
            data.append(255)
    return hashlib.sha256(data).hexdigest()


def verify_reload(trace):
    lines = [s for s in trace.splitlines() if s.startswith(("MAGS_HISTORY_", "MAGS_QA_DONE"))]
    need(lines and lines.pop() == "MAGS_QA_DONE" and len(lines) == len(STAGES)
         and all(s.startswith(PREFIX) for s in lines), "Missing or duplicate reload evidence")
    rows = [json.loads(s.removeprefix(PREFIX)) for s in lines]
    seen = rows[1]["selected"]["at"]
    need(type(seen) is int and 100 < seen < 2**63, "Invalid event time")
    original = [dict(stream=7, seq=71, age=35, sha256=digest(True)),
                dict(stream=7, seq=105, age=53, sha256=digest(False))]
    loss = [dict(unavailable="No Game stream"), dict(unavailable="No camera stream")]
    for row, (stage, action, event, enlarged, back) in zip(rows, STAGES):
        source = dict(id=event, connection=1, current=2, label="Recorded · prior connection",
                      at=seen + (event == 4), packets=original if event == 3 else loss)
        widths = row.get("widths")
        need(type(widths) is list and len(widths) == 2, f"Missing painted cards at {stage}")
        for side, width in enumerate(widths):
            if enlarged is None or enlarged == side:
                need(type(width) in (float, int) and math.isfinite(width) and 30 <= width <= 360,
                     f"Unexpected card size at {stage}")
            else:
                need(width is None, "The previous pair's second card is still painted")
        expected = dict(stage=stage, action=action, reloaded=back, selected=source, enlarged=enlarged,
                        related=5 if event == 3 else None, events=6, widths=widths,
                        connected=False, game=False, camera=False)
        need(json.dumps(row, sort_keys=True) == json.dumps(expected, sort_keys=True),
             f"Wrong capture, source identity, event or action at {stage}")
    need(min(rows[i]["widths"][0] for i in (2, 3)) > max(rows[i]["widths"][0] for i in (1, 5)),
         "Enlargement did not survive reconnect")
    return rows
