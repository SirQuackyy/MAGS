#!/usr/bin/env python3
"""Exercise named layouts with real GPUI inputs across two isolated launches."""
import argparse
import json
import os
from pathlib import Path
import subprocess


def checked_rows(phase, trace):
    """A trace with a guard or missing pre-dispatch focus is never a pass."""
    rows = []
    for line in trace.splitlines():
        if line.startswith(("MAGS_LAYOUT_GUARD ", "MAGS_RAIL_GUARD ")):
            raw = line.split(" ", 1)[1]
            if raw.startswith("{"):
                guard = json.loads(raw)
                if guard.get("phase") != phase or guard.get("index") != len(rows):
                    raise ValueError("Layout guard and trace disagree")
                if (not rows and guard.get("step") == "startup"
                        and guard.get("reason") == "inactive-display"):
                    raise RuntimeError(f"BLOCKED: inactive display before {phase}, no inputs sent")
                raise ValueError(f"Layout {phase} stopped before input {len(rows)} "
                                 f"({guard['step']}, expected {guard['expected']}): {guard['reason']}")
            raise ValueError(f"Legacy layout guard stopped {phase}: {raw}")
        if not line.startswith("MAGS_LAYOUT "):
            continue
        r = json.loads(line.split(" ", 1)[1])
        i = len(rows)
        if (r.get("phase") != phase or type(r.get("index")) is not int
                or r["index"] != i or r.get("active") is not True):
            raise ValueError(f"Missing active window or wrong layout receipt at {phase} input {i}")
        prev = rows[-1]["step"] if rows else None
        if prev in ("tab", "move-panel"):
            choice = f"Window(Hierarchy, {'false' if phase == 'dock' else 'true'})"
            if r["move"] != choice:
                raise ValueError(f"Layout {phase} input {i-1} ({prev}) did not open {choice}")
        if r["palette"] and r["panel"] or (r["move"] is not None or r["remove"] is not None) and not r["panel"]:
            raise ValueError(f"Conflicting layout controls at {phase} input {i}")
        expected = ("menu" if r["move"] is not None else "remove" if r["remove"] is not None
                    else "name" if r["panel"] else "palette" if r["palette"]
                    else "filter" if phase == "tools-save" and i in (13,14)
                    else "filter" if phase == "tools-column-save" and i in (5,6,7)
                    else "rail" if phase == "rail" and (2 <= i <= 12 or i == 14) else "main")
        if r.get("focus") != expected or (r["step"] in ("tab", "move-panel") and expected != "name"):
            raise ValueError(f"Expected {expected} focus at {phase} input {i}")
        if phase == "rail" and r["rail"].get("activationRequested") is not False:
            raise ValueError(f"Layout replay requested activation at input {i}")
        rows.append(r)
    return rows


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
        rows = checked_rows(phase, log.read_text())
        if phase == "rail" and len(rows) > 13:
            first = rows[13]["rail"]
            if first["tab"] != "Lighting" or first["focused"]:
                raise ValueError("Enter did not open Lighting and release rail focus at input 12")
        if not rows or rows[-1]["step"] != "finish" or rows[-1]["panel"]:
            raise ValueError(f"Incomplete layout input after {len(rows)} states in {log.name}")
        data = json.loads(local.read_bytes())
        if data["version"] != 1 or str(lab) in json.dumps(data):
            raise ValueError("Layout schema or project isolation failed")
        return rows, [(r["name"], r["mode"]) for r in data["rows"]]

    if args.rail:
        rows, names = replay("rail")
        verify_rail(rows, names, json.loads(local.read_bytes()),
                    json.loads(local.with_name("editor-layouts.json").read_bytes()))
        print("PASS simultaneous Hierarchy, Tools and Workspace, keyboard scroll, Lighting,"
              " panel focus, tabs, named and active preference")
        return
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
    if args.stale_backup:
        from layout_stale import verify
        verify(args.binary.resolve(), out, lab, env, local, checked_rows, replay)
        return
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


def verify_rail(rows, names, saved, active):
    """Check actual pre-input focus, scroll offsets and painted screen boxes."""
    steps = ("rail-toggle rail-browse end home left down right down down down down down "
             "enter rail-browse escape ctrl-k layouts enter draft enter rail-toggle "
             "ctrl-k layouts enter tab down down down down enter finish").split()
    if ([r["step"] for r in rows] != steps or names != [("Panorama", "Studio")]
            or any(r["error"] or r["unsaved"] or r["floating"] for r in rows)):
        raise ValueError("Unexpected rail sequence, window or persistence error")
    rail = [r["rail"] for r in rows]
    if any(r["tab"] != "Lighting" for r in rail[13:]) or rail[13]["focused"]:
        raise ValueError("Enter did not open Lighting and release rail focus at input 12")
    if (any(r.get("requests") != int(i >= 13) for i, r in enumerate(rail))
            or any(r.get("activationRequested") is not False for r in rail)):
        raise ValueError("Unverified or repeated rail activation or page request")
    for index, state in enumerate(rail):
        visible = 1 <= index <= 20 or index == 30
        if state["mounted"] != visible or state["on"] != visible:
            raise ValueError(f"Wrong rail visibility before {index}")
        if not visible:
            continue
        h, t, w = state["tree"], state["tools"], state["workspace"]
        if (any(not box or box[2] < 145 for box in (h, t, w))
                or h[1] < 90 or t[1] < 165 or w[1] < 75
                or h[0] + h[1] > t[0] + 1 or t[0] + t[1] > w[0] + 1):
            raise ValueError(f"Overlapping or inaccessible panel bounds before {index}")
    if (not all(r["focused"] for r in rail[2:13])
            or rail[3]["scroll"] >= -20 or abs(rail[4]["scroll"]) > 5
            or rail[5]["row"] != 'Family("Projects", false)'
            or rail[7]["row"] != 'Family("World", true)'
            or rail[12]["row"] != "Page(Lighting)"):
        raise ValueError("Tool focus, scroll, family expansion or keyboard choice failed")
    if (any(r["tab"] != "Home" for r in rail[:13])
            or not rail[14]["focused"] or rail[15]["focused"]
            or not rail[15]["sceneFocus"] or not rail[15]["treeFocus"]):
        raise ValueError("Lighting, Escape or focus handoff failed")
    if (rows[29]["move"] != "Stack(true)" or not saved["rows"][0]["stacked"]
            or active["stacked"] != [True, False, False] or active["tools"][0]["below"]):
        raise ValueError("Keyboard docking, named layout or preset scope failed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--rail", action="store_true", help="Test simultaneous tool and hierarchy navigation")
    parser.add_argument("--recovery", action="store_true", help="Test keyboard docking, resizing, backup repair and restart")
    parser.add_argument("--floating", action="store_true", help="Also open and redock a real Hierarchy window")
    parser.add_argument("--stale-backup", action="store_true", help="Change only the named-layout backup while the picker is open, then reopen and explicitly save")
    args = parser.parse_args()
    if sum((args.rail, args.recovery, args.stale_backup)) > 1:
        parser.error("--rail, --stale-backup and --recovery each require a fresh output directory")
    if args.floating and not args.recovery:
        parser.error("--floating requires --recovery")
    run(args)
