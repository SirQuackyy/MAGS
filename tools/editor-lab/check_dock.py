"""Check real GPUI dock gestures, Unity replies and live presentation in a marked lab."""
import re
import sys
from pathlib import Path


def check(log):
    events = [dict(field.split("=", 1) for field in row.split()[1:])
              for row in log.splitlines() if row.startswith("MAGS_DOCK_TEST ")]
    steps = "ctrl-1 browse-tools world lighting wait pick-left pick-right e f wait dock-tree dock-tools dock-resize dock-below wait dock-beside dock-expand wait dock-restore ctrl-1 finish"
    if [row["before"] for row in events] != steps.split():
        raise ValueError("Unexpected or incomplete dock input sequence")
    selected = {row["before"]: row for row in events}
    if not all(row["tab"] == "Lighting" for row in events[4:-1]) or events[-1]["tab"] != "Home":
        raise ValueError("Tool unexpectedly dismissed or wrong destination")
    if not all(row["dirty"] == "false" for row in events):
        raise ValueError("View actions dirtied a scene")
    if re.findall(r'^MAGS_RECEIPT "(pick|frame)" ok=(\w+)', log, re.M) != [
            ("pick", "true"), ("pick", "true"), ("frame", "true")]:
        raise ValueError("Expected two picks and one framing response")
    if selected["pick-right"]["selected"] != "false" or not all(row["selected"]=="true" for row in events[7:]):
        raise ValueError("Distinct object selection was lost")
    if selected["e"]["scene_focus"] != "true" or selected["dock-resize"]["scene_focus"] != "false":
        raise ValueError("Scene focus leaked into the tool")
    if selected["dock-tools"]["tree"] != "true" or selected["dock-resize"]["tree"] != "false":
        raise ValueError("Hierarchy and tools did not toggle")
    width = lambda key: float(selected[key]["width"])
    if width("dock-below") <= width("dock-resize")+40 or width("dock-restore") <= width("dock-expand")+100:
        raise ValueError("Resize or expand did not change the Scene bounds")
    if selected["dock-beside"]["below"] != "true" or selected["dock-expand"]["below"] != "false":
        raise ValueError("Dock orientation did not round trip")
    if selected["dock-restore"]["expanded"]!="true" or selected["ctrl-1"]["expanded"]!="false":
        raise ValueError("Expanded dock did not restore")
    if not all(int(b["seq"]) > int(a["seq"]) for a,b in zip(events[4:], events[5:])):
        raise ValueError("Camera stalled or reconnected during dock input")
    print("Live dock passed two distinct picks, framing, focus, rail, resize, placement and restore")


if __name__ == "__main__":
    check(Path(sys.argv[1]).read_text())
