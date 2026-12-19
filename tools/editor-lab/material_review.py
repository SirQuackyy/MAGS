"""Check a locally generated material and its source-bound Review refresh."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

from review_inputs import need


def run(binary, still, out, upscale=None):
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
    sources = {}
    for name, image in zip(("Beacon", "Lantern"), upscale or ()):
        source = lab / "Assets" / name / "Texture.png"
        source.parent.mkdir()
        source.write_bytes(image.read_bytes())
        sources[source] = hashlib.sha256(source.read_bytes()).hexdigest()
    if upscale:
        env["MAGS_CHECK_MANUAL_UPSCALE"] = "1"
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       check=True, timeout=100)
    text = log.read_text()
    if upscale:
        content = [line.removeprefix("MAGS_DIRECT_UPSCALE ") for line in text.splitlines()
                   if line.startswith("MAGS_DIRECT_UPSCALE ")]
        expected = ["manual-upscale-sources", "manual-upscale-nearest", "manual-upscale-run",
                    "manual-upscale-review", "view", "return", "complete"]
        need(content == expected and "MAGS_DIRECT_UPSCALE_FAILED" not in text and "panicked at" not in text,
             "Direct upscale replay missed a native step")
        outputs = {}
        for source, digest in sources.items():
            need(hashlib.sha256(source.read_bytes()).hexdigest() == digest, "Source image changed")
            output = source.with_name("Texture@2x.png")
            data = output.read_bytes()
            need(data[:8] == b"\x89PNG\r\n\x1a\n" and data[16:20] == (2 * int.from_bytes(
                source.read_bytes()[16:20], "big")).to_bytes(4, "big"), "Output was not doubled")
            metadata = json.loads(output.with_suffix(".provenance.json").read_text())
            need(metadata["generator"] == "studio-upscale" and metadata["derivedFrom"] == "Texture.png",
                 "Missing upscale provenance")
            outputs[output.parent.name] = hashlib.sha256(data).hexdigest()
        need(len(set(outputs.values())) == 2 and not (lab / "ProjectSettings").exists()
             and (shots / "saved.png").read_bytes() == scene, "Source or Scene identity changed")
        with binary.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        report = {"steps": content, "source": "direct local nearest-neighbour Texture Upscale",
                  "sameNamesDistinctComparisons": True, "outputs": outputs,
                  "scene": "saved Scene visible in Review", "binarySha256": digest}
        (out / "verified.json").write_text(json.dumps(report, indent=2) + "\n")
        print("Passed direct same-name batch, second comparison beside Scene and return")
        return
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
    parser.add_argument("--upscale", nargs=2, type=Path)
    args = parser.parse_args()
    run(args.binary, args.still, args.out, args.upscale)
