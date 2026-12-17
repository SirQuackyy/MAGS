"""Check a locally generated material and its source-bound Review refresh."""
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
    lab = out / "MediaLab"
    shots = lab / "Library/AgentBridge/shots"
    shots.mkdir(parents=True)
    (shots / "saved.png").write_bytes(scene)
    (lab / ".mags-disposable").touch()
    (lab / "Assets").mkdir()
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(out / "prefs"),
               MAGS_EDITOR_LAB=str(lab), MAGS_EDITOR="1", MAGS_EDITOR_START="materials",
               MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1", MAGS_CHECK_INPUT="materials",
               MAGS_CHECK_MATERIAL_OUTPUTS="1", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="")
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       check=True, timeout=100)
    text = log.read_text()
    need("MAGS_MATERIAL_REVIEW_FAILED" not in text and "panicked at" not in text,
         "Review replay reported a failure")
    observed = [line.removeprefix("MAGS_MATERIAL_REVIEW ") for line in text.splitlines()
                if line.startswith("MAGS_MATERIAL_REVIEW ")]
    expected = ["material-sample", "material-normal", "material-inspect",
                "refresh-output", "project-outputs", "return", "finish"]
    need(observed == expected, "Missing, repeated or out-of-order Review input")
    need("MAGS_TOOL_OUTPUT count=7 selected=2 kind=Image" in text,
         "Review did not start on the Normal map")
    need(not list((lab / "Assets").iterdir()) and not (lab / "ProjectSettings").exists()
         and (shots / "saved.png").read_bytes() == scene, "The replay edited the project")
    with binary.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    report = {"steps": observed, "source": "Material maps", "maps": 7, "selected": "Normal",
              "scene": "saved Scene visible in Review", "refresh": "same seven files and decoded Normal SHA-256",
              "projectOutputs": "explicit catalog switch and return to the same material",
              "assetsChanged": False, "binarySha256": digest}
    (out / "verified.json").write_text(json.dumps(report, indent=2) + "\n")
    print("Passed local material sample, Normal selection, seven-file Refresh and return")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--still", type=Path, required=True)
    args = parser.parse_args()
    run(args.binary, args.still, args.out)
