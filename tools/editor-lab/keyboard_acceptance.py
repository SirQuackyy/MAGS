"""Run native GPUI editor and composer input in one offline, disposable window."""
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
               MAGS_CHECK_INPUT="keyboard-acceptance", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream,
                       stderr=subprocess.STDOUT, timeout=90, check=True)
    lines = log.read_text().splitlines()
    rows = [json.loads(s.removeprefix("MAGS_EDIT_INPUT ")) for s in lines if s.startswith("MAGS_EDIT_INPUT ")]
    need(len(rows) == 60 and rows[-1]["step"] == "finish", "Incomplete keyboard replay")
    need(all(r["i"] == i and r["tab"] == "Home" and not r["busy"] and r["tool"] == 2
             for i, r in enumerate(rows)), "Duplicate dispatch or unsafe project action")
    need(all(rows[i]["root"] for i in [1, 3, 37, 38, 39, 40, 44]), "Reverse focus traversal failed")
    need(all(rows[i]["field"] for i in [2, *range(4, 37), *range(45, 51)]), "Field lost focus")
    need([r["i"] for r in rows if r["palette"]] == [41, 42, 43, 54, 55, 57, 58], "Palette precedence failed")
    need(rows[55]["gitKey"] == "" and rows[58]["autoKey"] == ""
         and all(row["autopilot"] == rows[0]["autopilot"] for row in rows),
         "Git save point or autopilot unexpectedly acquired a shortcut")
    sample = "A🌱水"
    need(rows[6]["selection"] == {"start": 0, "end": 4} and rows[7]["clipboard"] == "seed",
         "Select All or wrong-focus Console changed clipboard")
    need(rows[8]["clipboard"] == sample and rows[10]["text"] == sample * 2, "Copy or paste failed")
    need(rows[12]["text"] == "" and rows[12]["clipboard"] == sample * 2 and
         rows[13]["text"] == sample * 2 and rows[14]["text"] == "", "Cut history failed")
    need(rows[15]["text"] == sample * 2 and rows[17]["text"] == "" and
         rows[18]["text"] == sample * 2 and rows[21]["text"] == sample * 2,
         "Ctrl/Cmd clipboard or character-priority handling failed")
    need(all(rows[i]["text"] == "水" and rows[i]["marked"] == {"start": 0, "end": 1}
             for i in range(22, 27)), "Composition leaked an editor command, traversal or submission")
    need(rows[27]["text"] == "水🌱" and rows[27]["marked"] is None and rows[28]["text"] == sample * 2
         and rows[29]["text"] == "水🌱" and rows[30]["text"] == sample * 2, "Composition was not one edit")
    need(rows[32]["text"] == "B" and all(r["text"] == "B\n" for r in rows[33:]),
         "Redo survived a new edit, line break failed, or offline submit lost draft")
    actions = [s.split(" ", 1)[1] for s in lines if s.startswith("MAGS_CONTROL_ROUTE ")]
    need(actions == ["Panel(Scene)", "SaveAs", "SaveAs"], "Disabled/repeat/wrong-focus routing failed")
    submissions = [(i, line.split(" ", 1)[1]) for i, line in enumerate(lines)
                   if line.startswith("MAGS_COMPOSER_ROUTE ")]
    positions = [i for i, line in enumerate(lines) if line.startswith("MAGS_EDIT_INPUT ")]
    need([action for _, action in submissions] == ["Send", "QuickEdit", "QuickEdit"] and
         all(positions[j] < i < positions[j + 1] for j, (i, _) in enumerate(submissions, 47)),
         "A composer route was missing, duplicated or fired in the wrong context")
    need(not (lab / ".git").exists() and not list((lab / "Assets").iterdir()),
         "Keyboard replay changed the fixture project")
    print("PASS 60 native observations, in-memory clipboard, simulated IME, Tab traversal, disabled Save As")
    print("PASS one Send and two Quick Edit key variants reached the offline guard with the draft intact")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
