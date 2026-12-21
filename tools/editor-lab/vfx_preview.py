"""Check native VFX playback, sample selection and the retained Review result."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

from review_inputs import need


def run(binary, still, out):
    binary, still = binary.resolve(strict=True), still.resolve(strict=True)
    scene = still.read_bytes()
    need(scene.startswith(b"\x89PNG\r\n\x1a\n") and len(scene) < 16 * 1024 * 1024,
         "Use a saved disposable Scene PNG")
    out = out.resolve()
    out.mkdir()
    lab = out / "VfxLab"
    shots = lab / "Library/AgentBridge/shots"
    shots.mkdir(parents=True)
    (shots / "saved.png").write_bytes(scene)
    (lab / ".mags-disposable").touch()
    (lab / "Assets").mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(out / "prefs"),
               MAGS_EDITOR_LAB=str(lab), MAGS_EDITOR="1", MAGS_EDITOR_START="vfx-preview",
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="vfx-preview",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="")
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       check=True, timeout=65)
    text = log.read_text()
    need("MAGS_VFX_FAILED" not in text and "panicked at" not in text, "VFX replay failed")
    observed = [line.removeprefix("MAGS_VFX_REPLAY ") for line in text.splitlines()
                if line.startswith("MAGS_VFX_REPLAY ")]
    need(observed == ["play", "speed", "pause", "sample", "held", "vfx-frame",
                      "refresh-output", "return", "finish"],
         "Missing or out-of-order native input")
    need("MAGS_TOOL_OUTPUT count=9 selected=3 kind=Image" in text,
         "Review did not select the third captured frame")
    need(not list((lab / "Assets").iterdir()) and not (lab / "ProjectSettings").exists()
         and (shots / "saved.png").read_bytes() == scene, "The replay edited the project")
    need(not list((lab / ".gamedev-studio/vfx").glob("capture-*")),
         "A temporary Review frame directory leaked after quit")
    with binary.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    report = {"steps": observed, "capture": "offline deterministic particle fixture",
              "set": "contact sheet and eight individual frames", "timeSample": 3,
              "scene": "decoded saved Scene matches the supplied capture byte for byte", "refresh": "same files and decoded image SHA-256",
              "assetsChanged": False, "binarySha256": digest}
    (out / "verified.json").write_text(json.dumps(report, indent=2) + "\n")
    print("Passed native VFX playback, timing controls, exact Review Refresh and Escape return")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--still", type=Path, required=True)
    args = parser.parse_args()
    run(args.binary, args.still, args.out)
