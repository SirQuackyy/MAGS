"""Exercise local voice mixing. The lab must use its PCM-consuming silent sink."""
import argparse
import array
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
import wave

from review_inputs import need
from story_scrub import prepare, snapshot


def rows(log):
    return [json.loads(line.removeprefix("MAGS_VOICE ")) for line in log.read_text().splitlines()
            if line.startswith("MAGS_VOICE ") and line.endswith("}")]


def expected_peaks(path):
    """Independent double-precision reference, including one stereo frame per over."""
    with wave.open(str(path)) as clip:
        need(clip.getframerate() == 44100 and clip.getnchannels() == 1, "Fixture source")
        samples = array.array("h", clip.readframes(clip.getnframes()))
    peak = over = bar_peak = 0
    loudest = first = bar_sample = None
    for frame in range(96000):
        i, fract = divmod(frame * 44100, 48000)
        mono = samples[i] + (samples[min(i + 1, len(samples)-1)] - samples[i]) * fract / 48000
        sample = round(2.517 * 48000) + frame
        if abs(mono) > peak:
            peak, loudest = abs(mono), sample
        if abs(mono) + 24000 > 32768 and first is None:
            first = sample
        if sample * 160 // round(9.4 * 48000) == int(3.011 * 160 / 9.4) and abs(mono) > bar_peak:
            bar_peak, bar_sample = abs(mono), sample
        # Second.wav has +24000 on the left and -24000 on the right.
        over += abs(mono) + 24000 > 32768
    return (peak + 24000) / 32768, over, peak / 32768, (loudest, first, bar_sample)


def verify(trace, expected):
    mixed, over, solo, sample_positions = expected
    # Keep the original transport regression independent of the new inspection actions.
    added = ["find-peak", "first-over", "bar", "bar-play"]
    need([r["before"] for r in trace[7:11]] == added, "Missing interactive peak navigation")
    need(trace[7]["running"] and trace[7]["seconds"] > 1.4, "No playback before peak inspection")
    for r, target in zip(trace[8:11], sample_positions):
        need(r["audio"] and r["silent"] and r["scene"] and not r["editing"] and not r["job"]
             and not r["palette"] and not r["running"], "Peak navigation must pause locally")
        need(r["sample"] == target and abs(r["seconds"] - target / 48000) < 1e-9
             and r["frame"] == int(target * 30 / 48000), "Peak did not select the exact sample")
        need("beacon_lit" in r["info"] and "second_bell" in r["info"], "Overlapping lines missing")
    trace = trace[:7] + trace[11:]
    need(all(r["sample"] is None for r in trace), "Inspection survived playback or invalidation")
    steps = ["voice", "open", "play", "pause", "hold", "seek", "go", "scrub", "continue",
             "palette", "dismiss", "resume", "replace", "invalidated", "close", "reopen",
             "replay", "stop", "finish"]
    need([r["before"] for r in trace] == steps, "Incomplete mix trial")
    for i, t in enumerate(trace):
        step = steps[i]
        need(t["frame"] == min(281, int(t["seconds"] * 30 + 1e-8)), f"Clock mismatch before {step}")
        need(t["scene"] and not t["editing"] and not t["job"], f"Scene lost or edit before {step}")
        need(t["palette"] == (i == 10), f"Palette state before {step}")
        need(t["audio"] == t["silent"] == (2 <= i <= 14 or 16 <= i <= 17), f"Output before {step}")
        need(t["running"] == (i in [3, 7, 9, 12, 17]), f"Transport before {step}")
        if 2 <= i <= 12:
            need(t["rates"] == [44100, 48000], f"Missing sample rate before {step}")
            need(abs(t["peak"] - mixed) < 1e-6 and t["over"] == over,
                 f"Unexpected sample peak or overload count before {step}")
        if i in [3, 9, 12]:
            need(t["seconds"] > 2.8 and .01 < t["monitor"] <= .50001, f"No PCM before {step}")
        if i in [13, 14]:
            need(t["peak"] is None and "Source changed" in t["error"], "Stale mix remained available")
        elif i in [16, 17]:
            need(abs(t["peak"] - solo) < 1e-6 and t["over"] == 0, "Old clip used after invalidation")
        else:
            need(t["error"] is None, f"Unexpected error before {step}")
    for i in [1, 2, 8]:
        need(abs(trace[i]["seconds"] - 2.517) < 1e-7, "Failed exact cue seek")
    need(trace[4]["seconds"] == trace[5]["seconds"], "Paused cursor moved")
    need(trace[6]["frame"] == 42 and trace[7]["frame"] > 42, "Ruler seek failed")
    need(trace[10]["seconds"] == trace[11]["seconds"], "Palette did not pause output")


def make_tone(path, level):
    with wave.open(str(path), "wb") as clip:
        clip.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
        clip.writeframes(array.array("h", [level, -level] * 96000).tobytes())


def run(args, observe=None):
    binary, out, root, script, env = prepare(args)
    (root / ".mags-mix-test").touch()
    script.write_text(script.read_text().replace('at = 3.0, audio = "Assets/Missing.wav"',
                                                'at = 0.117, audio = "Assets/Second.wav"'))
    asset = root / "Assets/Second.wav"
    make_tone(asset, 24000)
    before = snapshot(root)
    env.update(MAGS_STORY_MIX="1", MAGS_CHECK_DRAW="1")
    log = out / "input.log"
    with log.open("x") as stream:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=stream, stderr=subprocess.STDOUT)
        try:
            start = time.monotonic()
            replaced = False
            while app.poll() is None:
                need(time.monotonic() - start < 90, "Mix replay timed out")
                trace = rows(log)
                if trace and not replaced and trace[-1]["before"] == "replace":
                    need(snapshot(root) == before, "Preparing the mix wrote to the project")
                    meta = asset.stat()
                    temp = asset.with_suffix(".replacement")
                    make_tone(temp, 0)
                    need(temp.stat().st_size == meta.st_size, "Fixture length mismatch")
                    before[asset.relative_to(root)] = hashlib.sha256(temp.read_bytes()).hexdigest()
                    os.utime(temp, ns=(meta.st_atime_ns, meta.st_mtime_ns))
                    temp.replace(asset)
                    replaced = True
                if observe:
                    observe(app.pid, len(trace))
                time.sleep(.04)
            need(app.returncode == 0, "Editor failed")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=10)
    verify(rows(log), expected_peaks(root / "Assets/Cue.wav"))
    need(replaced and snapshot(root) == before, "Project changed outside the replacement fixture")
    print("Passed 23 silent-sink GPUI checks, exact peak jumps, mixed-rate clipping, scrubbing and stale recovery")


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["approach", "beacon", "output"]:
        parser.add_argument(name, type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    return parser.parse_args()


if __name__ == "__main__":
    run(options())
