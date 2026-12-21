"""Check macOS GPUI command precedence and unsupported snap cancellation offline."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

from review_inputs import need


def run(args):
    need(sys.platform == "darwin", "This replay checks macOS Command aliases and excludes Ctrl+Y")
    binary = args.binary.resolve(strict=True)
    out = args.out.resolve()
    out.mkdir()
    root = out / "Lab"
    prefs = root / "Library/Preferences"
    prefs.mkdir(parents=True)
    (root / "Assets").mkdir()
    (root / ".mags-disposable").touch()
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="keyboard-guards", MAGS_CHECK_DRAW="1",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       timeout=90, check=True)
    verify(log.read_text().splitlines())
    need(not (root / ".git").exists() and not list((root / "Assets").iterdir()), "Unexpected project edits")
    print("PASS 65 GPUI observations, keyboard/action/palette agreement, modal and composer routing")
    print("PASS 8 offline tokenless move-grip checks, vertex and surface cancellation, increment snap")


def verify(lines):
    def observations(prefix):
        return [json.loads(s[len(prefix):]) for s in lines if s.startswith(prefix)]

    rows = observations("MAGS_GUARD ")
    grips = {v["step"]: v for v in observations("MAGS_GRIP ")}
    routes = [s.split(" ", 1)[1] for s in lines if s.startswith("MAGS_CONTROL_ROUTE ")]
    need(len(rows) == 65 and rows[-1]["step"] == "finish", "Incomplete replay")
    need(all(r["i"] == i and r["tab"] == "Home" and not r["busy"] and not r["autopilot"]
             and not r["vertex"] for i, r in enumerate(rows)), "Unexpected route or latched input")
    need(routes == ["Panel(Scene)", "Tool(1)", "Tool(2)", "Tool(1)", "Tool(2)", "Tool(1)", "Panel(Scene)"],
         "Missing, leaked or duplicate editor command")
    need(all(rows[i]["tool"] == 1 for i in (2, 4, *range(8, 65))) and
         all(rows[i]["tool"] == 2 for i in (1, 3, 5)), "Hotkey, GPUI action and palette disagree")
    need([i for i, r in enumerate(rows) if r["palette"]] == [6, 7, *range(41, 47)]
         and all(r["query"] == r["palette"] for r in rows), "Palette focus or modal guard failed")
    need([i for i, r in enumerate(rows) if r["field"]] == [*range(9, 33), 34, 36, 38, 39],
         "Shift, Ctrl or Cmd click outside a selectable row failed to focus the composer")
    text = "A🌱B"
    need(rows[10]["text"] == text and rows[11]["text"] == rows[12]["text"] == ""
         and rows[13]["text"] == text, "Unexpected macOS Ctrl+Y alias")
    need(rows[15]["text"] == "🌱B" and rows[16]["text"] == text and rows[18]["text"] == ""
         and rows[19]["text"] == text, "Delete escaped the text history")
    need([rows[i]["text"] for i in (25, 26, 27, 28, 29, 30, 31)] ==
         ["F", "Fz", "Fzx", "Fzx", "Fzx", "Fzxv", "FzxvV"]
         and all(r["text"] == "FzxvV" for r in rows[31:]),
         "A Scene key escaped the field or typed into an unfocused composer")
    expected_grips = ["grip-ctrl", "grip-cmd", "grip-v", "grip-shift-v", "grip-release", "grip-allow",
                      "grip-mod-ctrl", "grip-mod-cmd"]
    need([g["step"] for g in observations("MAGS_GRIP ")] == expected_grips
         and [r["step"] for r in rows[-9:-1]] == expected_grips, "Missing or duplicate grip observations")
    for step, grip in grips.items():
        need(not grip["token"] and not grip["vertex"], "Live or stuck grip")
        if step == "grip-allow":
            need(grip["pending"] is True and grip["value"] == .5, "Ctrl increment snap regressed")
        else:
            if step.startswith("grip-mod-"):
                need(.35 < grip["value"] < .37, "Stationary modifier check needs a nonzero free move first")
            need(grip["pending"] is False, "Unsupported snap promoted to a commit")
            warning = "vertexWarning" if step.endswith("-v") else "surfaceWarning"
            need(grip[warning], "Unsupported snap was not explained")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
