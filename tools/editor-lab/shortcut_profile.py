"""Exercise keyboard editing through the native GPUI palette in a disconnected lab."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

from review_inputs import need


def binding(name, code, mods=0):
    return {"identifier": {"path": name}, "combinations": [{"m_KeyCode": code, "m_Modifiers": mods}]}


def run(args):
    out = args.out.resolve()
    binary = args.binary.resolve(strict=True)
    out.mkdir()
    lab = out / "Project"
    prefs = lab / "Library/Preferences"
    prefs.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    local = prefs / "gamedev-studio/editor-shortcuts.json"
    unity = out / "Unity.shortcut"
    source = json.dumps({"m_Entries": [
        binding("Tools/Rect", 117), binding("Tools/Scale", 122, 2),
        binding("Custom/Unsupported", 106), binding("Tools/View", 107, 8),
    ]}).encode()
    unity.write_bytes(source)
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="shortcut-profile", MAGS_CHECK_DRAW="1",
               MAGS_UNITY_SHORTCUT_PROFILE=str(unity), GIT_CONFIG_NOSYSTEM="1",
               GIT_CONFIG_GLOBAL=os.devnull)
    for phase, count in [("edit", 26), ("reopen", 21), ("defaults", 6)]:
        log = out / (phase + ".log")
        with log.open("x") as stream:
            subprocess.run([binary], cwd=out, env=dict(env, MAGS_KEY_PHASE=phase), stdout=stream,
                           stderr=subprocess.STDOUT, timeout=50, check=True)
        rows = [json.loads(s.removeprefix("MAGS_SHORTCUT ")) for s in log.read_text().splitlines()
                if s.startswith("MAGS_SHORTCUT ")]
        need(len(rows) == count and rows[-1]["step"] == "finish", "Incomplete " + phase)
        need(all(r["i"] == i and not (r["panel"] and r["palette"]) for i, r in enumerate(rows)),
             "Conflicting keyboard owners")
        if sys.platform == "darwin":
            need(all(r["menu"] and r["menu"]["exact"] and r["menu"]["count"] > 0
                     and r["menu"]["move"] == r["label"] for r in rows),
                 "Installed platform menu actions or current shortcuts disagree with the registry")
        if phase == "edit":
            need(rows[2]["palette"] and rows[4]["panel"], "Palette failed to open shortcut editor")
            need(rows[5]["panel"]["details"] and rows[5]["panel"]["applied"] == 1 and
                 rows[5]["panel"]["skipped"] == 3, "Unity import report failed")
            need(rows[8]["panel"]["selected"] == "w" and rows[8]["panel"]["state"] == "Record"
                 and "Reserved" in rows[9]["panel"]["note"], "Undo was not reserved")
            need(rows[11]["panel"]["state"].startswith("Swap") and rows[11]["panel"]["changed"] == 0
                 and rows[12]["panel"]["changed"] == 2 and rows[12]["move"] == "W", "Unsafe conflict")
            need(rows[13]["move"] == "E" and rows[13]["rotate"] == "W"
                 and rows[14]["tool"] == 2 and rows[15]["tool"] == 1, "Swapped shortcut dispatch failed")
            need(rows[21]["panel"]["move"] == "i" and rows[22]["panel"] is None
                 and rows[22]["label"].endswith("E"), "Discard leaked a draft")
            need(rows[24]["palette_move"] == "E" and not rows[25]["palette"],
                 "Palette ignored the active shortcut or leaked input")
            expected = {"w": "e", "e": "w", "t": "u"}
        elif phase == "reopen":
            need(rows[0]["move"] == "E" and rows[2]["tool"] == 1 and rows[3]["tool"] == 2,
                 "Reopened profile failed")
            need(rows[10]["move"] == "I" and rows[11]["tool"] == 2 and rows[12]["tool"] == 1,
                 "Old key dispatched or new key failed")
            need(rows[16]["panel"]["state"] == "Defaults" and rows[17]["panel"]["changed"] == 3,
                 "Reset lacked confirmation")
            need(rows[18]["move"] == "W" and rows[19]["tool"] == 1 and rows[20]["tool"] == 2,
                 "Defaults failed to activate")
            expected = {"w": "w", "e": "e", "t": "t"}
        else:
            need([row["tool"] for row in rows[2:]] == [1, 2, 4, 4], "Imported alias survived reset")
            expected = {"w": "w", "e": "e", "t": "t"}
        need(json.loads(local.read_text()) == expected, "Wrong saved preference")
        need(unity.read_bytes() == source and not list((lab / "Assets").iterdir())
             and not (lab / ".git").exists(), "Profile editor changed source or project")
        print(phase, count, "native observations", expected, flush=True)
    print("PASS GPUI keyboard editor, protected Undo, conflict, swap, discard, save, restart and defaults")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
