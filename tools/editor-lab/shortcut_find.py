"""Search the keyboard editor from the mouse and keyboard in a native offline window."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from review_inputs import need


def run(args):
    out = args.out.resolve()
    binary = args.binary.resolve(strict=True)
    out.mkdir()
    lab = out / "Project"
    prefs = lab / "Library/Preferences"
    prefs.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="shortcut-profile", MAGS_CHECK_DRAW="1",
               MAGS_KEY_PHASE="find", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream,
                       stderr=subprocess.STDOUT, timeout=75, check=True)
    rows = [json.loads(s.removeprefix("MAGS_FIND_INPUT ")) for s in log.read_text().splitlines()
            if s.startswith("MAGS_FIND_INPUT ")]
    need(len(rows) == 50 and rows[-1]["step"] == "finish", "Missing input observations")
    need(all(r["i"] == i and not r["busy"] and r["move"] == "W" for i, r in enumerate(rows)),
         "Draft reached the active profile")
    p = [r["panel"] for r in rows]
    need(all(p[i] and not rows[i]["palette"] and rows[i]["tool"] == 2 for i in range(4, 44)),
         "Editor commands leaked through the modal")
    need(rows[5]["typing"] and p[6]["results"] == ["ctrl-s", "ctrl-shift-s"]
         and [p[i]["selected"] for i in (6, 7, 8)] == ["ctrl-s", "ctrl-shift-s", "ctrl-s"],
         "Search or filtered keyboard navigation failed")
    need(all(rows[i]["typing"] and not p[i]["results"] and p[i]["state"] == "Browse"
             and not p[i]["changed"] for i in range(10, 15)) and p[13]["query"] == "nonsens",
         "Empty results edited a hidden row or swallowed text editing")
    need(p[15]["selected"] == "w" and p[16]["state"] == "Record" and
         p[17]["state"].startswith("Swap") and p[18]["changed"] == 2
         and p[18]["move"] == "e" and p[18]["rotate"] == "w",
         "Filtered conflict did not require a confirmed swap")
    need(p[19]["query"] == "" and p[20]["filter"] == "Draft"
         and p[20]["results"] == ["w", "e"] and p[20]["selected"] != p[21]["selected"]
         and p[22]["selected"] == p[20]["selected"] and p[23]["filter"] == "All",
         "Mouse draft filter, navigation or clear failed")
    need(rows[24]["typing"] and p[25]["results"] == ["w"] and p[26]["filter"] == "Fixed"
         and not p[26]["results"] and p[27]["state"] == "Browse" and p[28]["results"] == ["w"],
         "The old owner or a hidden key handled a filtered shortcut")
    need([p[i]["filter"] for i in range(30, 34)] == ["Custom", "Draft", "Fixed", "All"]
         and p[30]["results"] == ["w", "e"] and "ctrl-z" in p[32]["results"],
         "Mouse and keyboard filter states disagree")
    need(all(rows[i]["typing"] and rows[i]["marked"] and p[i]["state"] == "Browse"
             and p[i]["query"] == "水" for i in (35, 36))
         and not rows[37]["marked"] and p[37]["results"] == ["ctrl-z"]
         and "required" in p[38]["note"], "Composition or fixed command protection failed")
    need(rows[40]["typing"] and p[41]["results"] == ["ctrl-shift-s"]
         and "required" in p[42]["note"], "Symbol chord lookup or fixed Save As failed")
    need(not p[44] and rows[45]["tool"] == 1 and not (prefs / "gamedev-studio/editor-shortcuts.json").exists()
         and not list((lab / "Assets").iterdir()) and not (lab / ".git").exists(),
         "Discard failed or project files changed")
    need([r["tool"] for r in rows[45:48]] == [1, 2, 1] and p[48] and not p[49],
         "Menu action dispatch disagreed with keyboard or palette")
    print("PASS 50 GPUI shortcut-search observations, mouse and keyboard filters, draft owner, marked text and discard")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
