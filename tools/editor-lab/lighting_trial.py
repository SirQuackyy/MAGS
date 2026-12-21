"""Exercise the local material rig and compare exact bytes before and after."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from review_inputs import need


def verify(log, saved=False):
    trace = [json.loads(line.removeprefix("MAGS_LIGHT_TRIAL "))
             for line in log.read_text().splitlines() if line.startswith("MAGS_LIGHT_TRIAL ")]
    steps = ["next", "press", "drag", "outside", "stray", "center", "unlock", "pin",
             "field", "invalid", "angle", "reset", "previous", "restore", "finish"]
    need([t["before"] for t in trace] == steps, "Incomplete Lighting replay")
    for i, t in enumerate(trace):
        step = steps[i]
        need(t["scene"] and not t["busy"] and not t["applied"], f"Scene or write state before {step}")
        need(t["locked"] == (i <= 6), f"Exposure lock before {step}")
        need(t["invalid"] == (step == "angle"), f"Numeric validation before {step}")
        need(t["dragging"] == (step in ("drag", "outside")), f"Wipe capture before {step}")
        ratio = {"drag": .2, "outside": .75, "stray": 1., "center": 1.}.get(step, .5)
        need(abs(t["split"] - ratio) < .005, f"Divider moved before {step}")
        a = "Sunny Day" if i <= 7 else "Golden Hour"
        b = "Sunny Day" if step in ("next", "restore") else "Golden Hour"
        from_project = saved and b == "Golden Hour"
        need(t["saved"] == from_project, f"Preset source before {step}")
        pitch = 31.5 if step == "reset" else 50. if b == "Sunny Day" else 18.25 if saved else 12.
        need((t["a"], t["b"], t["pitch"]) == (a, b, pitch), f"Wrong preset state before {step}")
        need(t["same"] == (a == b and step != "reset"), f"Unexpected pixel match before {step}")


def snapshot(root):
    return {p.relative_to(root): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in root.rglob("*") if p.is_file()}


def run(args):
    binary = args.binary.resolve(strict=True)
    need(sys.platform == "darwin" and binary.is_file(), "Use a Mac development build")
    out = args.output.resolve()
    out.mkdir()
    root = out / "Project"
    shots = root / "Library/AgentBridge/shots"
    shots.mkdir(parents=True)
    (root / "Assets").mkdir()
    (root / ".mags-disposable").touch()
    need(args.still.is_file() and not args.still.is_symlink() and args.still.stat().st_size <= 10 << 20,
         "Use a small local saved still")
    with args.still.open("rb") as source:
        need(source.read(8) == b"\x89PNG\r\n\x1a\n", "Expected PNG")
    shutil.copyfile(args.still, shots / "saved.png")
    if args.saved:
        folder = root / "Design/lighting"
        folder.mkdir(parents=True)
        (folder / "GoldenHour.toml").write_text(
            'name = "Golden Hour"\n[sun]\npitch = 18.25\nyaw = 45\ncolor = "#FF9052"\n'
            '[post]\nenabled = true\nexposure = 0.75\n')
    before = snapshot(root)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(out), LANG="en_US.UTF-8",
               XDG_CONFIG_HOME=str(out / "preferences"), GIT_CONFIG_GLOBAL=os.devnull,
               GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1", MAGS_EDITOR_START="lighting", MAGS_CHECK_INPUT="lighting-trial")
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], env=env, cwd=out, check=True, stdout=stream,
                       stderr=subprocess.STDOUT, timeout=80)
    need(snapshot(root) == before, "Lighting preview wrote to the fixture")
    verify(log, args.saved)
    print("Passed 15 native Lighting observations, pixel comparison, wipe, angle input and reset")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("still", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--saved", action="store_true",
                        help="Override Golden Hour in the disposable project and check the source")
    run(parser.parse_args())
