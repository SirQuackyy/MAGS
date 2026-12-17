"""Check a reversible GPUI Review surface and a saved, offline Scene.

Create a new lab with create <lab> <scene.png> <asset.png>. Use an isolated
HOME with MAGS_EDITOR=1 MAGS_EDITOR_LAB=<lab> MAGS_DISABLE_STREAM=1
MAGS_CHECK_DRAW=1 MAGS_CHECK_INPUT=repeat MAGS_CHECK_REVIEW_SCENE=1.
MAGS_REVIEW_SCENE_HOLD_MS=8000 holds the final split for a screenshot.
Check combined stdout and stderr with check <lab> <input.log>.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path

from review_inputs import need

SCENE = Path("Library/AgentBridge/shots/scene.png")
ASSET = Path("Assets/Beacon.png")
MARKERS = (".mags-disposable", ".mags-review-scene")
STEPS = ("sample", "dock", "saved", "expand", "dock-key", "expand-key", "restore", "finish")


def png(path):
    need(not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= 16 * 1024**2,
         "Expected a bounded local PNG")
    data = path.read_bytes()
    need(data.startswith(b"\x89PNG\r\n\x1a\n"), "Expected PNG input")
    return data


def digest(data):
    return hashlib.sha256(data).hexdigest()


def create(lab, scene, asset):
    images = [png(scene), png(asset)]
    need(images[0] != images[1], "Use distinct images")
    lab.mkdir(exist_ok=False)
    for marker in MARKERS:
        (lab / marker).touch(exist_ok=False)
    for path, data in zip([SCENE, ASSET], images):
        (lab / path).parent.mkdir(parents=True)
        with (lab / path).open("xb") as target:
            target.write(data)
    (lab / ".review-inputs").write_text("\n".join(map(digest, images)))


def rectangle(row, field):
    rect = row[field]
    need(isinstance(rect, list) and len(rect) == 4 and all(type(n) in (float, int)
         and math.isfinite(n) and 0 <= n < 16000 for n in rect), f"Invalid {field} bounds")
    x, y, w, h = rect
    need(w >= 180 and h >= 40, f"Clipped {field}")
    return x, y, w, h


def check(lab, log):
    need(not lab.is_symlink() and not (lab / "ProjectSettings").exists()
         and all(not (lab / name).is_symlink() and (lab / name).is_file()
                 for name in (*MARKERS, ".review-inputs")), "Expected a disposable lab")
    for path in (SCENE, ASSET):
        need(not any((lab / p).is_symlink() for p in path.parents), "Linked fixture folder")
    hashes = [digest(png(lab / name)) for name in (SCENE, ASSET)]
    need(hashes == (lab / ".review-inputs").read_text().splitlines() and hashes[0] != hashes[1],
         "Saved Scene or reviewed file changed")
    need(not any(s in log for s in ("MAGS_REVIEW_PANE_BLOCKED", "MAGS_REPEAT_BLOCKED",
                                    "MAGS_INPUT_TIMEOUT", "MAGS_INPUT_GUARD", "panicked at")),
         "Blocked Review replay")
    rows = [json.loads(line.split(" ", 1)[1]) for line in log.splitlines()
            if line.startswith("MAGS_REVIEW_PANE ")]
    need([row["before"] for row in rows] == list(STEPS), "Incomplete or reordered replay")
    sizes = {}
    for i, row in enumerate(rows):
        docked = i in (2, 3, 5, 7)
        need(row["docked"] is docked and row["cached"] is (i >= 3)
             and row["pinned"] is (i > 0) and row["sceneFocus"] is False, f"Wrong state at {STEPS[i]}")
        need(row["layout"] is True and row["sameImage"] is True and row["sameLoad"] is True
             and row["asset"] == hashes[1] and row["zoom"] == 1 and row["pan"] == [0, 0],
             f"Preview or layout changed at {STEPS[i]}")
        x, y, w, h = rectangle(row, "canvas")
        need(sizes.setdefault(docked, (w, h)) == (w, h), "Restored canvas size changed")
        if docked and i >= 3:
            sx, sy, sw, sh = rectangle(row, "scene")
            need(sx + sw <= x + 1 or sy + sh <= y + 1, "Scene overlaps the image")
        else:
            need(row["scene"] is None, "A hidden Scene was still painted")
    need(sizes[False] != sizes[True], "Review never reflowed")
    return {"observations": len(rows), "full": sizes[False], "docked": sizes[True],
            "sameLoad": True, "savedScene": hashes[0], "reviewAsset": hashes[1]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for command, paths in (("create", ("lab", "scene", "asset")), ("check", ("lab", "log"))):
        action = commands.add_parser(command)
        for path in paths:
            action.add_argument(path, type=Path)
    args = parser.parse_args()
    if args.command == "create":
        create(args.lab, args.scene, args.asset)
    else:
        print(json.dumps(check(args.lab, args.log.read_text()), indent=2))
