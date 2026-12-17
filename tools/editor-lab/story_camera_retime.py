"""Strict before-input receipts for the opt-in camera path timing trial."""
import math
import struct
from review_inputs import need
from story_camera_duplicate import same, STALE

STEPS = ("open next retime unchanged mark ime-enter invalid reject start focus-end narrow block end "
         "preview apply undo redo edit-again alter cancel edit-race change race stale-apply close "
         "discard finish").split()
HITS = {"open": 8, "next": 23, "retime": 4, "unchanged": 1, "reject": 1, "block": 1,
        "apply": 1, "edit-again": 4, "cancel": 2, "edit-race": 4, "stale-apply": 1, "close": 2}
DISTANCE_STEPS = ("open next retime unchanged balance revert mark ime-enter compose-click invalid reject start "
                  "focus-end pace narrow block end preview apply undo redo edit-again balance-again alter "
                  "cancel edit-race pace-race change race stale-apply close discard finish").split()
DISTANCE_HITS = {**HITS, **dict.fromkeys(("balance", "revert", "compose-click", "pace", "balance-again",
                                        "pace-race"), 6)}
PACED = set("revert narrow block end preview apply alter cancel change race stale-apply close".split())
BOUNDS = "Enter a start before the end, within 0–2.4 seconds."
COLLISION = "Keys 1 and 2 are too close. Keep at least 1 ms between adjacent keys."


def bounds(step, distance=False):
    end = "1.501" if distance else "1.5"
    if distance:
        step = {"balance": "unchanged", "revert": "unchanged", "compose-click": "ime-enter",
                "pace": "narrow", "balance-again": "alter", "pace-race": "change"}.get(step, step)
    if step in ("unchanged", "mark"):
        return 0, "0", "2.4"
    if step in ("ime-enter", "invalid"):
        return 0, "1", "2.4"
    if step in ("reject", "start"):
        return 0, "2.4", "2.4"
    if step in ("focus-end", "narrow"):
        return int(step == "narrow"), "0.3", "2.4"
    if step in ("block", "end"):
        return 1, "0.3", "0.301"
    if step in ("preview", "apply"):
        return 1, "0.3", end
    if step in ("alter", "change", "cancel", "race", "stale-apply", "close"):
        start = "0.3" if step in ("alter", "change") else "0.1" if step == "cancel" else "0.125"
        return 0, start, end
    return None, None, None


def keys(start, end, *, clip=False, balanced=False, source=None):
    # This independent fixture has one interior key, an uneven distance into
    # the move. Both hold keys are part of Unity's clip only.
    ratio = math.sqrt(27) / (math.sqrt(27) + math.sqrt(108)) if balanced else 1.125123 / 2.4
    if source is not None and not balanced:
        # A second edit starts with the exact draft left by Apply and Redo.
        # Reusing the original shot ratio loses the previous edit's rounding.
        first, interior, last = (k["t"] for k in source)
        ratio = (interior - first) / (last - first)
    middle = start + ratio * (end - start)
    offsets = [[1., 2., 3.], [4., 5., 6.], [10., 11., 12.]]
    values = [{"t": t, "offset": v} for t, v in zip((start, middle, end), offsets)]
    if clip:
        for item in values:
            item["t"] = math.floor(item["t"] * 1000 + .5) / 1000.
        if start > 0:
            values.insert(0, {"t": 0., "offset": offsets[0]})
        if end < 2.4:
            values.append({"t": 2.4, "offset": offsets[-1]})
    return values


def speed(clip):
    def seconds(t):
        return struct.unpack("<f", struct.pack("<f", t))[0]

    # Read the three moving keys on the Unity float clip clock. Exclude
    # boundary holds from the range and include both legs of this move.
    rates = [math.dist(a["offset"], b["offset"]) / (seconds(b["t"]) - seconds(a["t"]))
             for a, b in zip(clip, clip[1:]) if a["offset"] != b["offset"]]
    lo, hi = format(min(rates), ".3f"), format(max(rates), ".3f")
    span = lo if lo == hi else f"{lo}–{hi}"
    return f"Projected {span} local u/s  ·  Draft only"


def expected(step, stale, *, distance=False):
    steps = DISTANCE_STEPS if distance else STEPS
    hits = DISTANCE_HITS if distance else HITS
    paced = distance and step in PACED
    active = step not in ("open", "finish")
    moved = active and steps.index(step) >= steps.index("undo") and step != "redo"
    current = (0.3, 1.501 if distance else 1.5) if moved else (0., 2.4)
    selected = int(step != "next") if active else None
    focus, start, end = bounds(step, distance)
    fields = [start, end, "0", "0"] if start is not None else None
    marked = step in ("ime-enter", "invalid", "compose-click")
    error = (STALE if stale and fields else BOUNDS if step in ("reject", "start")
             else COLLISION if step in ("block", "end") else None)
    proposal = (float(start), float(end)) if fields else None
    enabled = not (marked or stale or error or (proposal == current and (not paced or moved))) if fields else None
    draft = keys(*current, balanced=distance and moved) if active else None
    preview = keys(*proposal, balanced=paced, source=draft) if enabled else None
    path = {"all": False if fields else None, "mode": "linear", "slot": hits.get(step),
            "keys": preview, "projected": keys(*proposal, clip=True, balanced=paced, source=draft) if enabled else None}
    timing = {"open": bool(fields), "selected": selected if enabled else None,
              "cursor": preview[selected]["t"] if enabled else None,
              "scriptKeys": keys(0., 2.4, clip=True) if active else None}
    result = dict(before=step, scene=True, windowActive=True, busy=False, palette=False, active=active,
                selected=selected, cursor=draft[selected]["t"] if active else None,
                custom=True if active else None, dirty=moved if active else None,
                duration=2.4 if active else None, stale=stale if active else None,
                keys=draft, planKeys=keys(*current, clip=True, balanced=distance and moved),
                undo=int(moved) if active else None, redo=int(step == "redo") if active else None,
                fields=fields, focus=focus, marked=marked, error=error, applyEnabled=enabled,
                notice=STALE if stale else None, path=path, timing=timing)
    if distance:
        result["distance"] = dict(active=paced if fields else None,
                                  speed=speed(path["projected"]) if paced and enabled else None)
    return result


def verify_distance(trace):
    verify(trace, distance=True)


def verify(trace, *, distance=False):
    steps = DISTANCE_STEPS if distance else STEPS
    hits = DISTANCE_HITS if distance else HITS
    need([r.get("before") for r in trace] == steps, "Wrong Retime input order")
    for row in trace:
        step = row["before"]
        stale = step in ("close", "discard") or (step == "stale-apply" and row.get("stale") is True)
        want = expected(step, stale, distance=distance)
        path = row.get("path")
        need(isinstance(path, dict) and "hit" in path, f"Missing measured input before {step}")
        hit = path["hit"]
        if step in hits:
            need(isinstance(hit, list) and len(hit) == 2 and all(type(v) in (int, float)
                 and math.isfinite(v) and v > 0 for v in hit), f"Missing rendered hit before {step}")
        else:
            need(hit is None, f"Unexpected click before {step}")
        want["path"]["hit"] = hit
        for key, value in want.items():
            need(key in row and same(row[key], value), f"Wrong Retime property {key} before {step}")
