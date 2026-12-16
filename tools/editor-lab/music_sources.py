"""Exercise Music → Review → Music with a saved Scene and two different local stems."""
import argparse
import json
import math
import os
from pathlib import Path
import shutil
import struct
import subprocess
import wave

from review_inputs import need
from story_scrub import snapshot


def verify(log):
    rows = [json.loads(line.removeprefix("MAGS_STEMS ")) for line in log.read_text().splitlines()
            if line.startswith("MAGS_STEMS ")]
    need([r["before"] for r in rows] == ["open", "return", "finish"], "Incomplete source tour")
    need([r["tab"] for r in rows] == ["Music", "Review", "Music"], "Wrong source or return panel")
    need(all(r["scene"] and not r["mix"] and r["active"] == 1 and r["peaks"] == 2 for r in rows),
         "Lost Scene, started the mix or changed the selection")
    for r in rows[::2]:
        need(r["target"] and not r["count"] and r["source"] is None,
             "Missing input target or stale review")
    review = rows[1]
    need(review["count"] == 2 and review["source"] == "Detail.wav" and review["kind"] == "audio",
         "Wrong layer or viewer")
    need(review["duration"] == 3 and review["state"] == 0, "Wrong decoder or automatic playback")


def run(args):
    out = args.out.resolve()
    binary = args.binary.resolve(strict=True)
    out.mkdir()
    lab = out / "Project"
    shots = lab / "Library/AgentBridge/shots"
    shots.mkdir(parents=True)
    shutil.copyfile(args.still, shots / "saved.png")
    (lab / "Assets").mkdir()
    for marker in [".mags-disposable", ".mags-music-sources"]:
        (lab / marker).touch()
    for i, stem in enumerate(["Bed", "Detail"]):
        with wave.open(str(lab / "Assets" / f"{stem}.wav"), "wb") as clip:
            clip.setparams((1, 2, 24000, 0, "NONE", "not compressed"))
            samples = [int(17000 * math.sin(t * .093) * math.sin(t * .00018))
                       for t in range(24000 * (2 + i))]
            clip.writeframes(struct.pack(f"<{len(samples)}h", *samples))
    before = snapshot(lab)
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(out / "preferences"),
               APPDATA=str(out / "preferences"), LANG="en_US.UTF-8", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(lab), MAGS_DISABLE_STREAM="1", MAGS_CHECK_INPUT="music-sources",
               MAGS_CHECK_DRAW="1", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
    if args.direct:
        env["MAGS_MUSIC_ACTION"] = "direct"
    log = out / "input.log"
    with log.open("x") as stream:
        subprocess.run([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT,
                       timeout=60, check=True)
    verify(log)
    need(before == snapshot(lab), "Read-only review changed the project")
    print("Passed selected stem, paused waveform, retained Scene, Escape return and unchanged files")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--still", type=Path, required=True)
    parser.add_argument("--direct", action="store_true", help="Use the cue panel action instead of the Inspector")
    run(parser.parse_args())
