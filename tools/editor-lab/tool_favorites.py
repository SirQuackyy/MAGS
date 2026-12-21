"""Exercise palette shortcuts, pins and recents across three disconnected launches."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess

from review_inputs import need


def run(args):
    out = args.out.resolve()
    binary = args.binary.resolve(strict=True)
    image = args.capture.resolve(strict=True)
    need(image.suffix.lower() == ".png" and 0 < image.stat().st_size < 16 * 1024 * 1024, "Use a lab still")
    out.mkdir()
    lab = out / "Project"
    prefs = lab / "Library/Preferences"
    shots = lab / "Library/AgentBridge/shots"
    shots.mkdir(parents=True)
    (lab / "Assets").mkdir()
    (lab / ".mags-disposable").touch()
    frame = shots / "snapshot.png"
    shutil.copyfile(image, frame)
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="favorite-tools", MAGS_EDITOR_START="lighting",
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    if os.environ.get("MAGS_CHECK_DRAW") == "1":
        env["MAGS_CHECK_DRAW"] = "1"
    tool = "material_generate"
    for phase, n in [("pin", 8), ("reopen", 6), ("recent", 2)]:
        log = out / (phase + ".log")
        with log.open("x") as stream:
            subprocess.run([binary], cwd=out, env=dict(env, MAGS_PIN_PHASE=phase), stdout=stream,
                           stderr=subprocess.STDOUT, timeout=35, check=True)
        rows = [json.loads(s.removeprefix("MAGS_FAVORITE ")) for s in log.read_text().splitlines()
                if s.startswith("MAGS_FAVORITE ")]
        need(len(rows) == n and rows[-1]["step"] == "finish", "Incomplete " + phase)
        need(all(r["still"] for r in rows), "Lost saved Scene during " + phase)
        for row in rows:
            if row["step"] == "pin" or (row["step"] == "finish" and phase != "reopen"):
                need(row["tab"] == "Materials" and row["detail"] == tool, "Wrong destination or tool")
        if phase == "pin":
            need(rows[1]["palette"] and rows[2]["first"] == tool and not rows[3]["pinned"]
                 and rows[6]["first"] == "material generate", "Palette lookup, pin or Cmd+K failed")
        if phase == "reopen":
            need(rows[0]["pinned"] == [tool] and rows[1]["pinned"] == [tool]
                 and not rows[2]["pinned"] and rows[4]["palette"]
                 and rows[4]["first"] != "material generate" and not rows[5]["palette"], "Pin persisted after removal")
        stored = json.loads((prefs / "gamedev-studio/editor-tools.json").read_text())
        need(stored == dict(favorites=[tool] if phase == "pin" else [], recent=[tool]), "Wrong saved preferences")
        need(not list((lab / "Assets").iterdir()) and frame.read_bytes() == image.read_bytes()
             and not (lab / ".git").exists(), "Navigation changed project contents")
        print(phase, len(rows), "observations", stored, flush=True)
    print("PASS Ctrl+K and Cmd+K, tool search, pin, reopen, unpin, recent and unchanged project")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
