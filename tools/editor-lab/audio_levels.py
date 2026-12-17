"""Check Review level matching on macOS. Exercise the monitor iterator without a device."""
import argparse
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import time
import wave

from review_inputs import ART, MODELS, fingerprint, need, prepare


def tone(path, seconds, amplitude):
    need(path.is_file() and not path.is_symlink(), "Missing disposable audio")
    with wave.open(str(path), "wb") as output:
        output.setparams((1, 2, 24000, 0, "NONE", "PCM"))
        second = b"".join(struct.pack("<h", round(amplitude * math.sin(2 * math.pi * 440 * i / 24000)))
                           for i in range(24000))
        output.writeframes(second * seconds)


def check(rows):
    need([row["step"] for row in rows] == [
        "open", "sound", "match", "left", "right", "original", "left", "right", "return", "finish"
    ], "Incomplete native Review level sequence")
    need(all(row["review"] for row in rows[1:-1]) and not rows[-1]["review"],
         "Review closed early or failed to return to the editor")
    observed = rows[2:-1]
    need([row["current"] for row in observed] == [False, False, True, False, False, True, False],
         "Changed version unexpectedly")
    samples = [row["sample"] for row in observed]
    need([s["matched"] for s in samples] == [False, True, True, True, False, False, False],
         "Listening mode failed to follow the pair")
    for row in observed:
        s = row["sample"]
        need(s["paired"] and s["samples"] == 4800 and not s["looped"] and not s["output_open"]
             and not s["output_error"] and s["duration"] == (2 if row["current"] else 3), "Wrong audio or device opened")
        need(math.isfinite(s["rms"]) and s["rms"] > 0 and s["applied_db"] <= 0,
             "Invalid samples or amplification")
        expected = s["target"] if s["matched"] else s["lufs"]
        need(abs(s["lufs"] + s["applied_db"] - expected) < 0.001, "Incorrect gain")
    dry, wet, old, proposed, reset, old_dry, restored = samples
    need(wet["applied_db"] < -25 and abs(old["applied_db"]) < 0.001
         and abs(old["target"] - wet["target"]) < 0.001
         and abs(old["rms"] / wet["rms"] - 1) < 0.005
         and wet["rms"] == proposed["rms"] and old["rms"] == old_dry["rms"]
         and dry["rms"] == restored["rms"] == reset["rms"] and dry["rms"] > 20 * wet["rms"],
         "The monitored signal or original did not match")


def check_cues(rows):
    need([row["step"] for row in rows] == [
        "open", "sound", "cue", "left", "right", "cue-long", "left", "right", "return", "finish"
    ], "Incomplete waveform cue and A/B sequence")
    active = rows[2:-1]
    need([r["current"] for r in active] == [False, False, True, False, False, True, False],
         "A/B did not change the clip")
    for row, at in zip(active, [0, 1.2, 1.2, 1.2, 2.5, 2.0, 2.0]):
        sample = row["sample"]
        need(abs(sample["position"] - at) < .02
             and sample["duration"] == (2 if row["current"] else 3)
             and not sample["output_open"] and not sample["output_error"],
             "Cue changed on side switch, exceeded the shorter clip, or opened audio")
    need(not rows[-1]["review"], "Closing Review did not leave the transport")


def run(args):
    need(sys.platform == "darwin" and args.binary.is_file(), "Use a macOS development binary")
    out = args.out.resolve()
    need(not out.is_relative_to(args.sample.resolve()), "Use a fresh directory outside the sample")
    out.mkdir()
    root = out / "Project"
    prepare(args.sample, root, True)
    (root / ".mags-listen").touch()
    tone(root / MODELS / "Lantern_sound.wav", 3, 24576)
    tone(root / ART / "Lantern_sound.wav", 2, 768)
    before = fingerprint(root)
    (out / "before").write_text(before)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("MAGS_", "GIT_", "STUDIO_"))}
    env.update(HOME=str(out), XDG_CONFIG_HOME=str(out / "preferences"), GIT_ALLOW_PROTOCOL="",
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", MAGS_EDITOR_LAB=str(root),
               MAGS_EDITOR="1", MAGS_REVIEW_FIXTURE="1", MAGS_DISABLE_STREAM="1",
               MAGS_CHECK_INPUT="outputs", MAGS_CHECK_VARIANTS="1", MAGS_CHECK_AUDIO_LEVELS="1",
               MAGS_CHECK_DRAW="1")
    if args.cue:
        env["MAGS_CHECK_AUDIO_CUE"] = "1"
    log = out / "input.log"
    with log.open("x") as output:
        launch = dict(cwd=out, env=env, stdout=output, stderr=subprocess.STDOUT)
        if args.capture:
            with subprocess.Popen([args.binary.resolve()], **launch) as desktop:
                try:
                    deadline = time.monotonic() + 30
                    while desktop.poll() is None and time.monotonic() < deadline:
                        if '"step":"right"' in log.read_text(errors="replace"):
                            subprocess.run([args.capture.resolve(strict=True), str(desktop.pid), out/"cue.png"],
                                           check=True, timeout=5, stdout=subprocess.DEVNULL)
                            break
                        time.sleep(.06)
                    need(desktop.wait(timeout=25)==0 and (out/"cue.png").is_file(),
                         "Native cue review or capture failed")
                finally:
                    if desktop.poll() is None:
                        desktop.kill()
                        desktop.wait(timeout=5)
        else:
            subprocess.run([args.binary.resolve()], **launch, timeout=50, check=True)
    after = fingerprint(root)
    (out / "after").write_text(after)
    need(before == after, "Reviewed assets changed")
    rows = [json.loads(line.removeprefix("MAGS_LEVELS ")) for line in log.read_text().splitlines()
            if line.startswith("MAGS_LEVELS ")]
    (check_cues if args.cue else check)(rows)
    (out / ("cues.json" if args.cue else "levels.json")).write_text(json.dumps(rows, indent=2) + "\n")
    print("PASS native waveform seeking, A/B cue, shorter clip and silent unchanged sources" if args.cue
          else "PASS native monitor controls, fixed reference, silent PCM sample check and unchanged assets")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sample", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--cue", action="store_true")
    parser.add_argument("--capture", type=Path, help="Capture the visible cue during the native A/B replay")
    args = parser.parse_args()
    if args.capture and not args.cue:
        parser.error("--capture needs --cue")
    run(args)
