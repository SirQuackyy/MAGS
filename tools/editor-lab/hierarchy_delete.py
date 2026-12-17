"""Check native GPUI Delete review on an offline in-memory hierarchy.

The debug binary receives private window events only. An in-process receiver
checks the outgoing request without executing it. Unity Undo and deletion
are covered separately by PreviewObjectDeleteTests in a marked Editor lab.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess

from review_inputs import need

STEPS = ("ctrl-1 wrong-panel ctrl-4 held-delete ime-delete review-key "
         "ack-cancel enter review-click ack-escape escape review-action ack-stale "
         "tab switch-twin enter prefab blocked reset ctrl-5 project-delete ctrl-4 review-key ack-confirm "
         "tab held-enter ime-enter ctrl-z enter finish").split()
TWIN = "Offline fixture.unity  /  Pier  /  Lantern  ·  2"


def verify(lines):
    rows = [json.loads(s.split(" ", 1)[1]) for s in lines if s.startswith("MAGS_DELETE_INPUT ")]
    need(not any(s.startswith("MAGS_DELETE_STOP") for s in lines), "Replay guard failed")
    need([r["step"] for r in rows] == STEPS, "Incomplete or repeated input sequence")
    need([(i, r["action"]) for i, r in enumerate(rows) if r["action"] is not None] ==
         [(6, "reviewDelete"), (9, "reviewDelete"), (12, "reviewDelete"),
          (23, "reviewDelete"), (29, "deleteObject")],
         "Expected four read-only offers and one exact confirmation")
    for i, row in enumerate(rows):
        showing = i in (6, 7, 9, 10, 12, 13, 14, 15) or 23 <= i <= 28
        expected = "confirm" if i == 14 or 25 <= i <= 28 else "cancel" if showing else "editor"
        need(row["i"] == i and row["busy"] is (i == 29), f"Unexpected pending command at {i}")
        if i > 0:
            panel = "Scene" if i < 3 else "Project" if i in (20, 21) else "Hierarchy"
            need(row["panel"] == panel, f"Wrong panel at {i}")
        if i == 21:
            need(row["projectBlocked"] is True, "Missing Project Delete explanation")
        need(row["selected"] == ("first" if i in (14, 15) else "second"), f"Wrong twin at {i}")
        need(row["prefab"] is (i in (16, 17)), f"Unexpected prefab status at {i}")
        need(row["path"] == (TWIN if showing else None), f"Review path changed at {i}")
        need(row["focus"] == expected, f"Wrong review focus at {i}")
        need(row["ready"] is (showing and i not in (14, 15)), f"Wrong approval state at {i}")
    return rows


def run(args):
    binary = args.binary.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir()
    root = out / "Lab"
    prefs = root / "Library/Preferences"
    prefs.mkdir(parents=True)
    (root / "Assets").mkdir()
    (root / ".mags-disposable").touch()
    (root / ".mags-offline-delete").write_bytes(b"memory-only-v1")
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="hierarchy-delete", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    for key in ("DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "SYSTEMROOT"):
        if key in os.environ:
            env[key] = os.environ[key]
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       timeout=60, check=True)
    rows = verify(log.read_text().splitlines())
    need(not any((root / p).exists() for p in (".git", "ProjectSettings", "Library/AgentBridge"))
         and not list((root / "Assets").iterdir()), "Unexpected project changes")
    (out / "observations.json").write_text(json.dumps(rows, ensure_ascii=False, indent=2) + "\n")
    print("PASS GPUI offline fixture · keyboard, toolbar and action · same-name twin, "
          "stale focus, cancellation, IME, held keys, prefab and one intercepted confirmation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
