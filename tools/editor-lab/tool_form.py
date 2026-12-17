"""Type into the installed ability tool without a Studio, provider or Unity session."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

from review_inputs import need

STEPS = "ctrl-k type enter form-open fill form-view form-add ctrl-z ctrl-shift-z finish".split()


def verify(log):
    need(not any(v in log for v in ("MAGS_RECEIPT", "panicked at", "MAGS_CHECK_FAILED")), "Unexpected execution")
    tags = ("MAGS_FAVORITE ", "MAGS_FORM ")
    nav, inputs = [[json.loads(line[len(k):]) for line in log.splitlines() if line.startswith(k)] for k in tags]
    need([row["step"] for row in nav] == [row["step"] for row in inputs] == STEPS, "Missing native step")
    for i, (view, state) in enumerate(zip(nav, inputs)):
        need(view["still"] is True and view["palette"] is (i in (1, 2)), "Lost Scene or palette")
        if i == 2:
            need(view["first"] == "ability_build", "Wrong tool match")
        if i >= 3:
            need(view["tab"] == "Abilities" and view["detail"] == "ability_build", "Wrong tool dock")
        form = None if i < 4 else {"valid": i >= 5, "preview": i >= 6, "rows": 1}
        expected = {"step": STEPS[i], "composer": i >= 7, "form": form, "click": i in (3, 5, 6),
                    "draft": "inserted" if i in (7, 9) else "initial"}
        need(json.dumps(state, sort_keys=True) == json.dumps(expected, sort_keys=True), f"Unexpected state at {STEPS[i]}")
    return inputs


COMBAT = ("ctrl-k type enter combat-example combat-level combat-target "
          "combat-ability combat-all combat-reset finish").split()


def verify_combat(log):
    need(not any(v in log for v in ("MAGS_RECEIPT", "panicked at", "MAGS_CHECK_FAILED")),
         "Unexpected execution or event")
    nav, inputs = [[json.loads(line[len(k):]) for line in log.splitlines() if line.startswith(k)]
                   for k in ("MAGS_FAVORITE ", "MAGS_COMBAT ")]
    need([row["step"] for row in nav] == [row["step"] for row in inputs] == COMBAT, "Missing native step")
    for i, (view, state) in enumerate(zip(nav, inputs)):
        need(view["still"] is True and view["palette"] is (i in (1, 2)), "Lost Scene or palette")
        if i == 2:
            need(view["first"] == "ability_design", "Wrong ability match")
        if i >= 3:
            need(view["tab"] == "Abilities" and view["detail"] == "ability_design", "Wrong ability panel")
        expected = dict(step=COMBAT[i], empty=True, click=3 <= i <= 8, report=None)
        if i >= 4:
            # Independent check of the built-in Slash model before and after armor.
            level = 1 if i == 4 else 20
            protected = 6 <= i <= 8
            damage = 18 + (10 + 2 * (level - 1)) * .5
            rate = (damage * .7 - 4 if protected else damage) / .6
            expected["report"] = dict(example=True, count=1 if i == 7 else 5, level=level,
                                      target="brute" if protected else None, ability="slash",
                                      dps=round(rate, 2), ttk=round(400/rate, 2) if protected else None, intact=True)
        need(json.dumps(state, sort_keys=True) == json.dumps(expected, sort_keys=True),
             f"Unexpected ability comparison at {COMBAT[i]}")
    return inputs


def run(args):
    rig = getattr(args, "rig", False)
    need(not (args.combat and rig), "Select one comparison")
    out = args.out.resolve()
    binary, image = [p.resolve(strict=True) for p in (args.binary, args.capture)]
    need(binary.is_file() and image.suffix.lower() == ".png" and 0 < image.stat().st_size < 16 << 20, "Use a lab still")
    out.mkdir()
    lab = out / "Project"
    prefs = lab / "Library/Preferences"
    bridge = lab / "Library/AgentBridge"
    (bridge / "shots").mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    frame = bridge / "shots/snapshot.png"
    shutil.copyfile(image, frame)
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1", MAGS_PIN_PHASE="rig" if rig else "combat" if args.combat else "form",
               MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="favorite-tools", MAGS_EDITOR_START="lighting",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT, timeout=50, check=True)
    if rig:
        from tool_rig import verify_rig
        rows = verify_rig(log.read_text())
    else:
        rows = (verify_combat if args.combat else verify)(log.read_text())
    stored = json.loads((prefs / "gamedev-studio/editor-tools.json").read_text())
    need(stored == dict(favorites=[], recent=["camera_rig" if rig else "ability_design" if args.combat else "ability_build"]), "Unexpected preferences")
    need(not list((lab / "Assets").iterdir()) and frame.read_bytes() == image.read_bytes()
         and not (lab / ".git").exists() and not (bridge / "inbox").exists(), "Unexpected project change")
    need(not any(b"LanternDash" in p.read_bytes() for p in prefs.rglob("*") if p.is_file()), "Persisted draft")
    with (out / "verified.json").open("x") as proof:
        json.dump(dict(scope="GPUI and offline draft only", observations=rows), proof, indent=2)
    print("PASS camera framing, blends and unchanged draft" if rig else "PASS offline ability comparison and unchanged draft" if args.combat else "PASS tool form, validation, preview, add to draft, Undo/Redo and unchanged project")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--rig", action="store_true")
    parser.add_argument("--combat", action="store_true")
    run(parser.parse_args())
