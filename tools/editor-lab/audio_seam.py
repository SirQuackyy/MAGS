"""Silent Review replay with two deterministic PCM signals, no Editor or audio device."""
import argparse
import io
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import time
import wave

from dependency_order import inputs as pier_inputs, SOUND, PARENT, sha
from review_inputs import need

OLD = "Assets/_Project/Art/Models/pier/Lantern_sound.wav"
RATE = 24_000
HALF = RATE // 2
# Every observation precedes its own input. The first left/right switches
# sides while seam mode is open, and neither must resume the previous mode.
# name, current, seam, level-matched, input
STEPS = [
    ("inspect", False, False, False, "seam"),
    ("preview", False, True, False, None),
    ("match", False, True, False, "match"),
    ("matched", False, True, True, "left"),
    ("old", True, False, True, "seam"),
    ("reference", True, True, True, "right"),
    ("restored", False, False, True, "original"),
    ("again", False, False, False, "seam"),
    ("full", False, True, False, "seam"),
    ("finish", False, False, False, None),
]


def recording(seconds, amplitude):
    # Distinct head, body and tail. The last sample is negative and the
    # first positive. Reversing either section changes both byte checks.
    count = RATE * seconds
    data = bytearray()
    for i in range(count):
        if i < HALF:
            value = amplitude * (2 + (i // 1000) % 6) // 8
            period = 24
        elif i >= count - HALF:
            value = amplitude * (8 - ((i - count + HALF) // 1500) % 4) // 8
            period = 40
        else:
            value, period = amplitude // 4, 64
        data.extend(struct.pack("<h", value if i // period % 2 == 0 else -value))
    buff = io.BytesIO()
    with wave.open(buff, "wb") as out:
        out.setparams((1, 2, RATE, 0, "NONE", "PCM"))
        out.writeframes(data)
    return buff.getvalue()


def files():
    return {**pier_inputs(), SOUND: recording(3, 24576), OLD: recording(2, 1024)}


def pcm(data, seam):
    with wave.open(io.BytesIO(data), "rb") as src:
        need(src.getparams()[:3] == (1, 2, RATE), "Wrong source format")
        frames = src.readframes(src.getnframes())
    body = [v / 32768. for (v,) in struct.iter_unpack("<h", frames)]
    return body[-HALF:] + body[:HALF] if seam else body


def signal_hash(samples, db):
    gain, = struct.unpack("<f", struct.pack("<f", 10 ** (db / 20)))
    return sha(b"".join(struct.pack("<f", sample * gain) for sample in samples))


def waveform_hash(samples):
    need(len(samples) % 480 == 0, "Expected complete test columns")
    n = len(samples) // 480
    return sha(b"".join(struct.pack("<ff", min(0., min(samples[i:i+n])),
                                    max(0., max(samples[i:i+n]))) for i in range(0, len(samples), n)))


def box(v):
    return (isinstance(v, list) and len(v) == 4 and all(type(n) in (float, int)
            and 0 <= n < 10000 for n in v) and min(v[2:]) >= 9)


def verify(log, data):
    need(data == files(), "Unrecognized seam fixture")
    lines = [line for line in log.splitlines() if line.startswith("MAGS_AUDIO_SEAM")]
    need(len(lines) == len(STEPS) + 3 and lines[-1] == "MAGS_AUDIO_SEAM_DONE"
         and lines[3] == "MAGS_AUDIO_SEAM_CAPTURE preview" and "panicked" not in log,
         "Interrupted or incomplete seam trial")
    prefix = "MAGS_AUDIO_SEAM "
    rows = [json.loads(line[len(prefix):]) for line in lines if line.startswith(prefix)]
    need(len(rows) == len(STEPS) + 1 and rows[0].get("step") == "sound"
         and rows[0].get("sha") == sha(data[PARENT]) and rows[0].get("active") is True
         and box(rows[0].get("hit")),
         "Wrong parent attachment")
    goal = None
    owner = None
    for row, (step, old, seam, matched, action) in zip(rows[1:], STEPS):
        source = data[OLD if old else SOUND]
        sample = row["sample"]
        need(row["step"] == step and row["action"] == action and row["current"] is old
             and row["sha"] == sha(source) and row["active"] is True and row["decision"] is False,
             f"Wrong file, owner or action at {step}")
        need(sample["seam"] is seam and sample["matched"] is matched and sample["paired"] is True
             and sample["player"] is False and sample["monitor"] is False and sample["error"] is False
             and sample["looped"] is False and sample["rate"] == RATE and sample["channels"] == 1
             and sample["duration"] == (2 if old else 3), f"Wrong audio state at {step}")
        need(box(sample["wave"]) and box(sample["button"]) and sample["wave"][2] >= 200
             and sample["wave"][3] >= 80 and sample["boundary"] is seam,
             f"Missing painted preview at {step}")
        need((box(row["hit"]) and (action != "seam" or row["hit"] == sample["button"]))
             if action in ("seam", "match", "original") else row["hit"] is None,
             f"Invalid control target at {step}")
        generation = sample["generation"]
        need(type(generation) is int and generation >= 0, f"Missing ownership at {step}")
        if owner is not None:
            need(generation == owner + int(step in ("old", "restored")), f"View changed at {step}")
        owner = generation
        db = sample["applied_db"]
        target = sample["target"]
        if goal is None:
            goal = target
        need(all(type(v) in (int, float) and math.isfinite(v) for v in (db, target, sample["lufs"]))
             and db <= 0 and abs(target - goal) < .001
             and (abs(sample["lufs"] + db - target) < .001 if matched else db == 0)
             and (not matched or old or db < -20), f"Wrong match at {step}")
        signal = pcm(source, seam)
        need(sample["samples"] == len(signal) and sample["columns"] == 480
             and sample["pcm_sha"] == signal_hash(signal, db)
             and sample["wave_sha"] == waveform_hash(signal), f"Wrong sample or waveform bytes at {step}")
    return dict(observations=len(rows), sourceFiles=2, outputsOpened=0, changedAssets=0,
                seamFrames=HALF * 2, framesPerSide=HALF, devicePlayback="untested",
                scope="Disconnected GPUI, in-memory review and decoded PCM")


def install(out, data):
    out.mkdir(mode=0o700)
    root, home = out / "Project", out / "home"
    home.mkdir()
    for name, body in data.items():
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as stream:
            stream.write(body)
    for marker in (".mags-disposable", ".mags-listen", ".mags-audio-seam"):
        (root / marker).touch(exist_ok=False)
    return root, home


def unchanged(root, data):
    markers = {".mags-disposable", ".mags-listen", ".mags-audio-seam"}
    seen = set()
    for path in root.rglob("*"):
        need(not path.is_symlink(), "Link in disposable preview")
        if path.is_dir():
            continue
        rel = str(path.relative_to(root))
        need(rel in data or rel in markers, "Unexpected output in preview")
        expected = data.get(rel, b"")
        need(path.is_file() and path.stat().st_size == len(expected) and path.stat().st_nlink == 1
             and path.read_bytes() == expected, "Changed input in preview")
        seen.add(rel)
    need(seen == set(data) | markers, "Missing preview input")


def run(args, observe=None):
    binary = args.binary.resolve(strict=True)
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected a development desktop binary")
    data = files()
    out = args.out.resolve()
    root, home = install(out, data)
    unchanged(root, data)
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home/"preferences"), LANG="en_US.UTF-8",
               PATH="/usr/bin:/bin:/usr/sbin:/sbin", GIT_CONFIG_GLOBAL=os.devnull,
               GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="", MAGS_EDITOR="1",
               MAGS_EDITOR_LAB=str(root), MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="outputs", MAGS_REVIEW_FIXTURE="1", MAGS_CHECK_VARIANTS="1",
               MAGS_CHECK_AUDIO_LEVELS="1", MAGS_CHECK_AUDIO_SEAM="1")
    log = out / "input.log"
    captured = False
    with log.open("x") as stream:
        app = subprocess.Popen([binary], cwd=out, env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 60
            while app.poll() is None:
                need(time.monotonic() < deadline, "Seam trial timed out")
                if observe and not captured and "MAGS_AUDIO_SEAM_CAPTURE preview\n" in log.read_text():
                    observe(app.pid, "preview")
                    captured = True
                time.sleep(.04)
            need(app.returncode == 0, "Desktop failed")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=10)
    unchanged(root, data)
    report = verify(log.read_text(), data)
    need(not observe or captured, "Missed the marked capture")
    report["sources"] = {name: sha(body) for name, body in data.items()}
    with (out / "verified.json").open("x") as target:
        print(json.dumps(report, indent=2), file=target)
    print("PASS silent GPUI seam preview, verified PCM and waveform bytes, two sources unchanged")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    run(parser.parse_args())
