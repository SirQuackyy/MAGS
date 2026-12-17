#!/usr/bin/env python3
"""Exercise named layouts with real GPUI inputs across two isolated launches."""
import argparse
import json
import os
from pathlib import Path
import subprocess


def run(args):
    out = args.out.resolve()
    out.mkdir(exist_ok=False, parents=True)
    lab = out / "Project"
    prefs = lab / "Library/Preferences"
    prefs.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    local = prefs / "gamedev-studio/editor-named-layouts.json"
    env = dict(PATH=os.defpath, HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="layout-library", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)

    def replay(phase):
        log = out / (phase + ".log")
        with log.open("x") as stream:
            subprocess.run([args.binary.resolve()], cwd=out, timeout=60,
                           stdout=stream, stderr=subprocess.STDOUT,
                           env=dict(env, MAGS_LAYOUT_PHASE=phase), check=True)
        prefix = "MAGS_LAYOUT "
        rows = [json.loads(line[len(prefix):]) for line in log.read_text().splitlines()
                if line.startswith(prefix)]
        if not rows or rows[-1]["step"] != "finish" or rows[-1]["panel"]:
            raise ValueError("Incomplete layout input trace in " + log.name)
        data = json.loads(local.read_bytes())
        if data["version"] != 1 or str(lab) in json.dumps(data):
            raise ValueError("Layout schema or project isolation failed")
        return rows, [(r["name"], r["mode"]) for r in data["rows"]]

    if args.recovery:
        from layout_recovery import verify
        verify(replay, lab, local, args.floating)
        return
    save, names = replay("save")
    if (len(save) != 22 or not save[4]["panel"] or save[4]["palette"]
            or "already exists" not in (save[11]["error"] or "")
            or names != [("Lighting", "Studio"), ("Movement", "Playtest")]
            or save[-1]["mode"] != "Playtest"):
        raise ValueError("Save, duplicate rejection or preset switch failed")
    restore, names = replay("restore")
    if (len(restore) != 22 or names != [("Daylight", "Studio"), ("Movement", "Playtest")]
            or restore[0]["mode"] != "Playtest" or restore[3]["n"] != 2
            or restore[4]["renaming"] != 0 or restore[11]["selected"] != 1
            or restore[12]["selected"] != 0 or restore[13]["mode"] != "Studio"
            or restore[17]["mode"] != "Playtest" or restore[17]["previous"]
            or not restore[-1]["previous"]):
        raise ValueError("Rename, reopen, row focus, layout Undo or reset failed")
    remove, names = replay("remove")
    if (len(remove) != 17 or names != [("Daylight", "Studio")]
            or remove[4]["remove"] != 0 or remove[5]["remove"] != 0
            or remove[9]["n"] != 2 or remove[11]["remove"] != 1
            or remove[15]["n"] != 1 or remove[-1]["mode"] != "Playtest"):
        raise ValueError("Remove confirmation, cancellation or active mode changed")
    print("PASS named layouts, private restart, duplicate denial, rename, focus, Undo, reset and removal")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--recovery", action="store_true", help="Test keyboard docking, resizing, backup repair and restart")
    parser.add_argument("--floating", action="store_true", help="Also open and redock a real Hierarchy window")
    args = parser.parse_args()
    if args.floating and not args.recovery:
        parser.error("--floating requires --recovery")
    run(args)
