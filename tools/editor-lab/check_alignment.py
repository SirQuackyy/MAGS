"""Check a doubly opted-in North Pier MAGS_CHECK_INPUT=align run."""
import json
import math
import re
import sys
from pathlib import Path


def check(text):
    def need(ok, message):
        if not ok:
            raise ValueError(message)

    def vector(actual, expected):
        return len(actual) == 3 and all(math.isclose(a, b, abs_tol=0.002) for a, b in zip(actual, expected))

    steps = "ctrl-1 ctrl-3 inspector ctrl-1 held ime align undo finish".split()
    expected = ["select"]
    rows = []
    confirmation = None
    for line in text.splitlines():
        need(not line.startswith(("MAGS_ALIGN_FAILED", "MAGS_INPUT_TIMEOUT")), "Replay aborted")
        if line.startswith("MAGS_RECEIPT "):
            receipt = re.fullmatch(r'MAGS_RECEIPT "(select|alignToView|undo|snapshot)" ok=true ms=\d+', line)
            need(receipt and expected and receipt[1] == expected.pop(0), "Wrong or duplicate Unity action")
        if line.startswith("MAGS_ALIGN_CONFIRMED "):
            need(len(rows) == 7 and not expected and confirmation is None, "Unexpected align receipt")
            confirmation = json.loads(line.split(" ", 1)[1])
            need(0 <= confirmation["age"] <= 250 and 0 < confirmation["sequence"] <= rows[-1]["sequence"],
                 "Stale or unpainted alignment request")
        if not line.startswith("MAGS_ALIGN "):
            continue
        row = json.loads(line.split(" ", 1)[1])
        i = len(rows)
        need(not expected and i < len(steps) and row["step"] == steps[i], "Missing or unexpected action")
        need(row["chord"] in ("ctrl-shift-f", "cmd-shift-f"), "Wrong binding")
        need(row["panel"] == ("Inspector" if i in (2, 3) else "Scene"), "Wrong input context")
        if i:
            need(row["stream"] == rows[0]["stream"] and row["chord"] == rows[0]["chord"]
                 and row["sequence"] > rows[-1]["sequence"], "Stalled or replaced stream")
        if i < 7:
            need(row["dirty"] is False and (not rows or row["revision"] == rows[0]["revision"]),
                 "Unexpected pre-alignment edit")
        elif i == 7:
            need(confirmation and confirmation["revision"] == row["revision"] > rows[0]["revision"]
                 and row["dirty"] is True, "Missing confirmation for the edited object")
        else:
            need(row["revision"] > rows[7]["revision"], "No authoritative Undo result")
        need(vector(row["position"], (4, 3, -7) if i == 7 else (0, 0, 0))
             and vector(row["rotation"], (12.60438, 333.43495, 0) if i == 7 else (0, 0, 0))
             and vector(row["scale"], (1.25, 1, 0.85)), "Wrong pose or scale")
        if i == 6:
            expected = ["alignToView"]
        if i == 7:
            expected = ["undo", "snapshot"]
        rows.append(row)
    need(len(rows) == len(steps) and not expected, "Incomplete replay")
    return {"shortcut": "K31", "binding": rows[0]["chord"], "alignments": 1, "undos": 1,
            "paintedFrameAgeMs": confirmation["age"], "restoredPose": True,
            "dirtyAfterUndo": rows[-1]["dirty"], "saved": False,
            "ignored": ["Inspector", "held", "character input"]}


if __name__ == "__main__":
    print(json.dumps(check(Path(sys.argv[1]).read_text()), indent=2))
