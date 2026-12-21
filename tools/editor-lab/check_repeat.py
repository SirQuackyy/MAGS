"""Validate MAGS_CHECK_INPUT=repeat using the two same-aspect outputs.py PNGs."""
import json
import math
from pathlib import Path
import re
import sys


def check(text):
    def require(ok, message):
        if not ok:
            raise ValueError(message)

    steps = ("pin open-b repeat-2 hover-a hover-b repeat-3 hover-a hover-b actual fit "
             "repeat-1 clear finish").split()
    counts = [1, 1, 1, 2, 2, 2, 3, 3, 3, 3, 3, 1, 1]
    rows = []
    for line in text.splitlines():
        require(not line.startswith(("MAGS_REPEAT_BLOCKED", "MAGS_INPUT_TIMEOUT")), "Replay blocked")
        if line.startswith("MAGS_REPEAT "):
            rows.append(json.loads(line.split(" ", 1)[1]))
    require([r["before"] for r in rows] == steps, "Incomplete or reordered input")
    require([r["count"] for r in rows] == counts, "A tile control did not switch modes")
    require(rows[0]["sha"] != rows[2]["sha"], "Use two different same-aspect PNGs")
    for i, row in enumerate(rows):
        require(row["pinned"] is (0 < i < 12), "Pin or Clear A failed")
        require(row["wipe"] is (2 <= i < 12) and row["split"] == 0.5, "Wipe changed")
        require(row["sha"] == rows[0 if i < 2 else 2]["sha"], "Selection changed")
        require(math.isclose(row["ratio"] if i == 9 else row["zoom"], 1.0, abs_tol=1e-5),
                "1:1, Fit or zoom preservation failed")
    observations = {}
    for side, first, second, source in [("A", 4, 7, 0), ("B", 5, 8, 2)]:
        label = rows[first]["pixel"]
        require(label and label == rows[second]["pixel"], "2×2 and 3×3 probes disagree")
        match = re.fullmatch(rf"{side}(?: preview)?  ·  (\d+), (\d+)  ·  (#[A-F0-9]{{6}})  ·  A (\d+)", label)
        require(match and int(match[4]) <= 255, "Wrong side or invalid RGBA sample")
        width, height = rows[source]["decoded"]
        require((int(match[1]), int(match[2])) == (int(0.312341 * width), int(0.431137 * height)),
                "Probe does not follow the expected source UV")
        observations[side] = label
    return {"observations": len(rows), "compact": rows[2]["compact"], "samples": observations,
            "verified": ["Pin A", "2×2", "3×3", "matching UV", "1:1", "Fit", "1×1", "Clear A"]}


if __name__ == "__main__":
    print(json.dumps(check(Path(sys.argv[1]).read_text()), ensure_ascii=False, indent=2))
