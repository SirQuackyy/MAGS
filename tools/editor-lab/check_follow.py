"""Validate a development desktop's MAGS_CHECK_INPUT=follow North Pier log."""
import json
from pathlib import Path
import re
import sys


def check(text):
    def need(ok, message):
        if not ok:
            raise ValueError(message)

    steps = ("ctrl-1 follow held ctrl-3 inspector ctrl-1 prompt composer pane unlock "
             "menu f ctrl-k query enter reset again other finish").split()
    transitions = {"follow", "unlock", "menu", "f", "enter", "again"}
    locked = {2, 3, 4, 5, 6, 7, 8, 9, 11, 15, 17}
    rows, receipt = [], None
    expected = "select"
    for line in text.splitlines():
        need(not line.startswith(("MAGS_FOLLOW_FAILED", "MAGS_INPUT_TIMEOUT")), "Replay failed")
        if line.startswith("MAGS_RECEIPT "):
            match = re.fullmatch(r'MAGS_RECEIPT "(select|frame)" ok=true ms=\d+', line)
            need(match and expected == match[1] and receipt is None,
                 "Missing, repeated, failed or unexpected Unity command")
            receipt = match[1]
        if line.startswith("MAGS_FOLLOW "):
            need(receipt == expected, "Missing reply before next input")
            row = json.loads(line.split(" ", 1)[1])
            i = len(rows)
            need(i < len(steps) and row["step"] == steps[i], "Unexpected input")
            need(row["locked"] is (i in locked), "Follow state not confirmed")
            need(row["twin"] == int(i == 18) and row["dirty"] is False,
                 "Selection identity or scene state changed")
            need(row["panel"] == ("Inspector" if i in (4, 5) else "Scene"), "Unexpected panel")
            need(row["composer"] is (i in (7, 8)) and row["query"] is (i in (13, 14)),
                 "Unexpected field focus")
            need(row["pane"] is (i not in (7, 8, 13, 14)), "Unexpected editor focus")
            expected = "select" if steps[i] == "other" else "frame" if steps[i] in transitions else None
            receipt = None
            rows.append(row)
    need(len(rows) == len(steps) and receipt is None, "Incomplete replay")
    need(len({r["stream"] for r in rows}) == 1, "Camera reconnected")
    need(len({r["revision"] for r in rows[:-1]}) == 1 and rows[-1]["revision"] > rows[0]["revision"],
         "Unexpected selection revision")
    need(all(a["seq"] < b["seq"] for a, b in zip(rows, rows[1:])), "No fresh image between inputs")
    need(rows[16]["ack"] > rows[15]["ack"], "Reset did not reach Unity")
    return {"shortcut": "K28", "observations": len(rows), "frameRequests": len(transitions),
            "verified": ["Shift+F", "menu", "palette", "held", "Inspector", "composer",
                         "unlock", "ordinary Frame", "camera reset", "selection change"]}


if __name__ == "__main__":
    print(json.dumps(check(Path(sys.argv[1]).read_text()), indent=2))
