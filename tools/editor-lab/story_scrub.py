"""Exercise continuous scrubbing inside a disconnected native storyboard panel."""
import argparse
import array
import math
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import wave

from review_inputs import need


def verify(log):
    trace = [json.loads(line[11:]) for line in log.read_text().splitlines()
             if line.startswith("MAGS_SCRUB ")]
    expected = ["space", "press", "blend", "cut", "missing", "release-out", "stray",
                "left", "rewind", "release", "right", "audio", "release-audio", "down",
                "down-animation", "down-trigger", "up-from-trigger", "up", "up-audio", "up-dialogue", "right-cue", "left-cue",
                "missing-cue", "release-missing", "palette", "palette-row", "escape",
                "return-dialogue", "return-trigger", "go-to-shot", "finish"]
    need([t["before"] for t in trace] == expected, "Incomplete ruler trace")
    frames = [0, None, 24, 66, 72, 240, 281, 281, 280, 0, 0, 1,
              75, 75, 75, 99, 144, 99, 75, 75, 75, 76, 75, 162, 162, 162, 162, 162, 162, 144, 72]
    cues = {
        "release-audio": ("Audio", 2.517), "down": ("Audio", 2.517),
        "down-animation": ("Signals", 2.517), "down-trigger": ("Animation", 3.3),
        "up-from-trigger": ("Signals", 4.8), "up": ("Animation", 3.3),
        "up-audio": ("Signals", 2.517), "up-dialogue": ("Audio", 2.517),
        "right-cue": ("Dialogue", 2.517),
        **{step: ("Audio", 5.4) for step in expected[-8:-3]},
        "return-trigger": ("Dialogue", 5.4),
        "go-to-shot": ("Signals", 4.8), "finish": ("Camera", 2.4),
    }
    need(len(frames) == len(trace), "Incomplete timing expectations")
    for i, (t, frame) in enumerate(zip(trace, frames)):
        need(t["scene"] and t["playing"] == (i == 1), "Unexpected playback or lost Scene")
        step = t["before"]
        need(t["palette"] == (step in ("palette-row", "escape")), "Palette focus")
        need(t["waveforms"] == 1, "Expected one local waveform and one missing clip")
        need(t["lane"] == cues.get(step, (None,))[0], f"Wrong lane before {step}")
        if step in ("up-from-trigger", "go-to-shot"):
            link = t["trigger"]
            need(link and len(link) == 6 and link[:4] == [1, "beacon", "Lamp", "Dim"]
                 and abs(link[4] - 4.8) < 1e-8 and abs(link[5] - 2.4) < 1e-8,
                 "Wrong Animator, parameter, shot cut, or Timeline timestamp")
        else:
            need(t["trigger"] is None, f"Trigger details leaked into {step}")
        if step in cues:
            need(abs(t["seconds"] - cues[step][1]) < 1e-8, f"Lost exact timestamp before {step}")
        need(t["dragging"] == (i in (2, 3, 4, 5, 9, 12, 23)), f"Unexpected drag before {expected[i]}")
        if frame is None:
            need(t["frame"] > 0, "Clock did not advance")
            continue
        need(t["frame"] == frame, f"Wrong frame before {expected[i]}")
        shot = 0 if frame < 72 else (1 if frame < 222 else 2)
        need(t["shot"] == shot and t["board"] == (shot < 2), "Shot or missing board mismatch")
        need(t["blend"] == (i == 3), "Incorrect overlap window")


def snapshot(folder):
    return {p.relative_to(folder): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in folder.rglob("*") if p.is_file()}


def prepare(args):
    binary = args.binary.resolve(strict=True)
    need(sys.platform == "darwin" and binary.is_file(), "Use a Mac development build")
    out = args.output.resolve()
    out.mkdir()
    root = out / "Project"
    photos = root / "Library/AgentBridge/shots"
    photos.mkdir(parents=True)
    (root / "Assets").mkdir()
    (root / ".mags-disposable").touch()
    install = Path(__file__).resolve().parent / "storyboard/install.py"
    subprocess.run([sys.executable, "-B", install, root, args.approach, args.beacon], check=True)
    shutil.copyfile(args.approach, photos / "saved.png")
    script = root / "Design/cutscenes/pier-lights.toml"
    with wave.open(str(root / "Assets/Cue.wav"), "wb") as clip:
        clip.setparams((1, 2, 44100, 0, "NONE", "not compressed"))
        # Deterministic amplitude-modulated PCM. The preview must stay silent.
        samples = array.array("h", (int(20000 * math.sin(i * .072) * math.sin(i * .00032))
                                    for i in range(88200)))
        clip.writeframes(samples.tobytes())
    cue = """dialogue = [
    { line = "beacon_lit", at = 0.117, audio = "Assets/Cue.wav" },
    { line = "second_bell", at = 3.0, audio = "Assets/Missing.wav" },
]
animations = [{ target = "Lamp", at = 0.9, clip = "Assets/Pulse.anim", duration = 1.3 }]
signals = [{ name = "Light", at = 0.117 }]
triggers = [{ target = "Lamp", trigger = "Dim", at = 2.4 }]"""
    script.write_text(script.read_text().replace('id = "beacon"', 'id = "beacon"\nblend = 0.4\n' + cue))
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(out), LANG="en_US.UTF-8",
               XDG_CONFIG_HOME=str(out / "preferences"), GIT_CONFIG_GLOBAL=os.devnull,
               GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root),
               MAGS_DISABLE_STREAM="1", MAGS_EDITOR_START="storyboard", MAGS_CHECK_INPUT="story-scrub")
    return binary, out, root, script, env


def run(args):
    binary, out, root, _, env = prepare(args)
    before = snapshot(root)
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], env=env, cwd=out, check=True, stdout=stream,
                       stderr=subprocess.STDOUT, timeout=50)
    need(snapshot(root) == before, "Storyboard preview wrote to the fixture")
    verify(log)
    print("Passed 31 GPUI storyboard, Animator cue, subframe cue, waveform, marker navigation and focus observations")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["approach", "beacon", "output"]:
        parser.add_argument(name, type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
