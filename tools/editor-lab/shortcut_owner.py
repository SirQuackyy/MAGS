"""Exercise remapped shortcuts and delayed GPUI events in a real detached Inspector."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys

from review_inputs import need


PROFILE = b'{"w":"i","ctrl-3":"ctrl-u"}'
STEPS = ("ctrl-1 w i held-i up-i menu-rotate tab type-i menu-move ctrl-z shift-tab "
         "ctrl-3 ctrl-u ctrl-shift-d ctrl-1 menu-undo tab held-ctrl-shift-d ctrl-1 "
         "ctrl-u menu-move tab i menu-inspector ctrl-1 finish").split()
ROUTES = {0: "Panel(Scene)", 2: "Tool(1)", 5: "Tool(2)", 12: "Panel(Inspector)",
          13: "ToggleWindow", 18: "Panel(Scene)", 22: "Tool(1)",
          23: "Panel(Inspector)", 24: "Panel(Scene)"}
BLOCKS = {14: "key", 15: "action", 16: "key", 19: "key", 20: "action", 21: "key"}


def verify(lines, platform):
    """Attribute every command and refusal to its input, including empty intervals."""
    rows, done = [], False
    events = [[] for _ in STEPS]
    for line in lines:
        if not line.startswith(("MAGS_OWNER", "MAGS_CONTROL_ROUTE")):
            continue
        need(not done, "Extra observations after completion")
        if line.startswith("MAGS_OWNER "):
            rows.append(json.loads(line.split(" ", 1)[1]))
            need(len(rows) <= len(STEPS), "Too many input observations")
        elif line == "MAGS_OWNER_DONE":
            done = True
        elif line.startswith(("MAGS_OWNER_BLOCK ", "MAGS_CONTROL_ROUTE ")):
            need(rows, "Unexpected dispatch before replay")
            events[len(rows)-1].append(line)
        else:
            raise ValueError("Keyboard replay aborted or unrecognized receipt")
    need(done and len(rows) == len(STEPS), "Incomplete window ownership replay")
    for i, (step, row) in enumerate(zip(STEPS, rows)):
        active = "Inspector" if 14 <= i <= 18 or i == 24 else "Main"
        stale = i in BLOCKS
        target = ("Main" if active == "Inspector" else "Inspector") if stale else active
        field = 7 <= i <= 10
        need(row["i"] == i and row["step"] == step, f"Unexpected event at {i}")
        need(row["active"] == active and row["target"] == target and row["targetActive"] is (not stale)
             and row["detached"] is (i >= 14),
             f"Window ownership or attachment changed at {i}")
        need(row["root"] is (not field) and row["field"] is field
             and row["text"] == ("i" if i in (8, 9) else ""), f"Text or retained focus changed at {i}")
        need(row["panel"] == ("Inspector" if 13 <= i <= 18 or i == 24 else "Scene")
             and row["tool"] == (1 if 3 <= i <= 5 or i >= 23 else 2), f"Wrong panel or tool at {i}")
        need(row["menu"] is True and row["move"] == "I"
             and row["inspect"] == ("Cmd+U" if platform == "darwin" else "Ctrl+U"),
             f"Menu or active shortcut differs at {i}")
        expected = []
        if i in ROUTES:
            expected.append("MAGS_CONTROL_ROUTE " + ROUTES[i])
        if stale:
            expected.append("MAGS_OWNER_BLOCK " + BLOCKS[i])
        need(events[i] == expected, f"Missing, late or duplicate command or refusal at {i}")
    return {"observations": len(rows), "editorCommands": len(ROUTES),
            "inactiveWindowRefusals": len(BLOCKS), "menuEntriesMatched": True}


def prepare(out):
    out.mkdir(mode=0o700)
    lab = out / "Lab"
    prefs = lab / "Library/Preferences"
    local = prefs / "gamedev-studio/editor-shortcuts.json"
    local.parent.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch(exist_ok=False)
    token = secrets.token_hex(16)
    (lab / ".mags-shortcut-owner").write_text(token)
    local.write_bytes(PROFILE)
    return dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
                APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
                MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1",
                MAGS_CHECK_INPUT="shortcut-profile", MAGS_CHECK_DRAW="1",
                MAGS_KEY_PHASE="ownership", MAGS_SHORTCUT_NONCE=token,
                GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)


def unchanged(out, env):
    lab = out / "Lab"
    local = lab / "Library/Preferences/gamedev-studio/editor-shortcuts.json"
    need(not any(p.is_symlink() for p in (lab, lab / "Assets", local, lab / ".mags-shortcut-owner"))
         and (lab / ".mags-disposable").read_bytes() == b""
         and (lab / ".mags-shortcut-owner").read_text() == env["MAGS_SHORTCUT_NONCE"]
         and local.read_bytes() == PROFILE and not list((lab / "Assets").iterdir())
         and not any((lab / name).exists() for name in (".git", "ProjectSettings")),
         "Disconnected lab or profile changed")


def run(args):
    binary = args.binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected a native MAGS debug executable")
    out = args.out.resolve()
    env = prepare(out)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       timeout=55, check=True)
    summary = verify(log.read_text().splitlines(), sys.platform)
    unchanged(out, env)
    summary.update(scope="Native GPUI scripted input and installed menu actions, offline",
                   platform=sys.platform, inputSha256=hashlib.sha256(log.read_bytes()).hexdigest())
    with (out / "verified.json").open("x") as stream:
        json.dump(summary, stream, indent=2)
    print(json.dumps(summary))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
