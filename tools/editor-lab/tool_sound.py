"""Click the real local SFX controls in a new GPUI lab. No audio device or Unity."""
import argparse
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import stat
import struct
import subprocess
import sys
import time

from review_inputs import need


# Independent in-memory rendering of the unmodified 87cd6184 sfx::render.
# Bucket the raw mono signal into 480 min/max columns, round to a thousandth
# and SHA-256 the signed little-endian i16 pairs in display order.
REFERENCE = {
    ("coin", 0): (3021, "Square", "ce2b740b030bf3cf25812a4ba703f3c0be8fbc4628fc824c4693eb46c0598b4f"),
    ("coin", 1): (1538, "Square", "c00a7ec14c7b85798285ad0a022dd2367ef6b07e6772de234b343a444f049559"),
    ("laser", 0): (5546, "Saw", "ef4bb85e77cbd0f464af59435ae33d49fc4d881609d7ef19fce1b9b1922d3487"),
}
# Measured separately by generating, mastering and decoding laser_01.wav.
# This includes both quantization boundaries. Previewing never writes a WAV.
MASTER = (5546, "Saw", "383a67fe1c32966b8daa9ee2db6ca05a80f64b88920299dc5b1066649d5b79c4")
MASTER_PEAK = -17.158320948034632
SEED = 426496268  # FNV-1a over b"coin", low 32 bits, no workflow salt.
TOOL = "sfx_generate"
# Records precede each input. "pin" still has no explicit seed. The Wave
# snapshot must show the same signal with a newly populated seed input.
STEPS = [
    ("palette", "", None, None), ("query", "", None, None), ("locate", "", None, None),
    ("prepare", "form-open", None, None), ("coin", "fx-coin", "", None),
    ("render", "form-view", "coin", None), ("next", "fx-next", "coin", 0),
    ("pin", "fx-pin", "coin", 1), ("wave", "", "coin", 1),
    ("prev", "fx-prev", "coin", 1), ("again", "fx-next", "coin", 0),
    ("edit", "fx-laser", "coin", 1), ("invalidated", "", "laser", None),
    ("rebuild", "form-view", "laser", None), ("finish", "", "laser", 0),
    ("compare", "fx-master", "laser", 0), ("review", "", "laser", 0),
    ("source", "fx-raw", "laser", 0), ("restored", "", "laser", 0),
]
READY = "MAGS_SOUND_WAVE"
DONE = "MAGS_SOUND_DONE"


def unique(pairs):
    row = dict(pairs)
    need(len(pairs) == len(row), "Duplicate receipt field")
    return row


def exact(a, b):
    return json.dumps(a, sort_keys=True, allow_nan=False) == json.dumps(b, sort_keys=True, allow_nan=False)


def coords(value, n):
    return (isinstance(value, list) and len(value) == n and
            all(type(x) in (float, int) and math.isfinite(x) and 0 < x < 20000 for x in value))


def verify(text):
    need(len(text) < 2_000_000 and "panicked at" not in text, "Oversized log or panic")
    lines = [line for line in text.splitlines() if "MAGS_" in line]
    need(len(lines) == len(STEPS)+2 and lines[9] == READY and lines[-1] == DONE,
         "Expected exactly one ordered capture, one completion and no other commands")
    rows = []
    for i, (name, control, preset, index) in enumerate(STEPS):
        line = lines[i + int(i >= 9)]
        need(line.startswith("MAGS_SOUND "), "Unexpected execution or missing observation")
        row = json.loads(line[len("MAGS_SOUND "):], object_pairs_hook=unique)
        need(isinstance(row, dict), "Bad receipt")
        hit = row.get("hit")
        need(coords(hit, 2) if control else hit is None, f"Wrong measured hit at {name}")
        expected = dict(step=name, tab="Lighting" if i < 3 else "SurfaceAudio", palette=i in (1, 2),
                        detail=None if i < 3 else TOOL, still=True, requestEmpty=True, active=True,
                        control=control, hit=hit, form=None)
        pinned = i >= 8
        if preset is not None:
            expected["form"] = dict(preset=preset, seed=str(SEED) if pinned else "", preview=None)
        if index is not None:
            form = row.get("form")
            preview = form.get("preview") if isinstance(form, dict) else None
            need(isinstance(preview, dict), f"No current take at {name}")
            mastered = name in ("review", "source")
            frames, wave, sha = MASTER if mastered else REFERENCE[preset, index]
            peak = preview.get("peak")
            need(type(peak) in (int, float) and abs(peak - (MASTER_PEAK if mastered else -3.0)) < .001, f"Wrong sample peak at {name}")
            painted = preview.get("paint")
            # The lower preset buttons may need scrolling into view only for
            # "edit". The preceding two visits must see the exact pinned waveform.
            if name != "edit" or painted is not None:
                bounds = painted.get("bounds") if isinstance(painted,dict) else None
                need(coords(bounds, 4) and bounds[2] >= 80 and 50 <= bounds[3] <= 60,
                     f"Waveform missing or clipped at {name}")
                painted = dict(bounds=bounds, columns=480, sha256=sha)
            expected["form"]["preview"] = dict(preset=preset, index=index, variations=4,
                seed=SEED, pinned=pinned, master=True, mastered=mastered, wave=wave, rate=44100, channels=1,
                frames=frames, peak=peak, paint=painted, player=False)
        need(exact(row, expected), f"Wrong form, paint, owner, input or sound at {name}")
        rows.append(row)
    return rows


def file(path, limit):
    s = path.lstat()
    need(path.resolve(strict=True) == path and stat.S_ISREG(s.st_mode) and s.st_nlink == 1
         and s.st_size <= limit, "Expected a bounded local file, without links")
    return path.read_bytes()


def binary_pin(binary):
    need(binary.is_file() and os.access(binary, os.X_OK), "Expected a development executable")
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(data[:4] in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
             "Expected a macOS development executable")
        for key in (b"MAGS_SOUND_WAVE", b"MAGS_SOUND_DONE", b"MAGS_SOUND_ABORT",
                    b"unexpected Play", b".mags-sound-lab", b"fx-coin", b"fx-laser", b"fx-pin", b"fx-master", b"fx-raw"):
            need(data.find(key) >= 0, "Missing silent sound harness")
        return hashlib.sha256(data).hexdigest()


def prepare(out, capture, hold, *, phase="sound"):
    need(phase in ("sound", "catalog", "catalog-conditional"), "Unsupported offline replay")
    need(500 <= hold <= 10000 and not os.path.lexists(out) and out.parent.is_dir()
         and out == out.resolve(), "Use a new output and a 500–10000 ms hold")
    image = file(capture, 16 << 20)
    need(len(image) >= 24 and image[:8] == b"\x89PNG\r\n\x1a\n"
         and all(1 <= n <= 4096 for n in struct.unpack(">II", image[16:24])), "Use a bounded PNG lab Scene")
    out.mkdir(mode=0o700)
    lab = out / "Project"
    (lab / "Assets").mkdir(parents=True)
    marker = "catalog" if phase == "catalog-conditional" else phase
    for name in (".mags-disposable", f".mags-{marker}-lab"):
        (lab / name).touch(exist_ok=False)
    frame = lab / "Library/AgentBridge/shots/snapshot.png"
    frame.parent.mkdir(parents=True)
    frame.write_bytes(image)
    prefs = lab / "Library/Preferences"
    env = dict(PATH="/usr/bin:/bin", HOME=str(out), XDG_CONFIG_HOME=str(prefs),
               APPDATA=str(prefs), XDG_DATA_HOME=str(out/"data"), LANG="en_US.UTF-8",
               MAGS_EDITOR="1", MAGS_DISABLE_STREAM="1", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="favorite-tools", MAGS_EDITOR_START="lighting",
               MAGS_PIN_PHASE=phase, MAGS_EDITOR_LAB=str(lab),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0", GIT_OPTIONAL_LOCKS="0")
    if phase == "sound":
        env["MAGS_SOUND_HOLD_MS"] = str(hold)
    return lab, env


def snapshot(lab):
    need(lab.is_dir() and lab.resolve(strict=True) == lab, "Changed project owner")
    result = {}
    prefs = lab / "Library/Preferences"
    for p in [lab, *lab.rglob("*")]:
        need(not p.is_symlink(), "Unexpected project link")
        if p == prefs or prefs in p.parents:
            need(p.relative_to(prefs).as_posix() in (".", "gamedev-studio",
                 "gamedev-studio/editor-tools.json", "gamedev-studio/config.toml"),
                 "Unexpected preference output")
            if not p.is_dir():
                body = file(p, 1 << 20)
                need(all(token not in body for token in (b'"preset"', b'"seed"', str(SEED).encode())),
                     "Persisted sound draft")
            continue
        info = p.lstat()
        identity = [info.st_dev, info.st_ino]
        if not p.is_dir():
            identity.extend([info.st_mtime_ns, hashlib.sha256(file(p, 16 << 20)).hexdigest()])
        result[p.relative_to(lab).as_posix()] = identity
    return result


def run(args, observe=None):
    need(sys.platform == "darwin", "Use a macOS development build")
    binary = args.binary.resolve(strict=True)
    pin = binary_pin(binary)
    out, capture = args.out.absolute(), args.capture.absolute()
    lab, env = prepare(out, capture, args.hold_ms)
    baseline = snapshot(lab)
    log = out / "input.log"
    seen = False
    with log.open("x") as sink:
        app = subprocess.Popen([binary], env=env, cwd=out, stdout=sink, stderr=subprocess.STDOUT)
        try:
            start = time.monotonic()
            while app.poll() is None:
                need(time.monotonic() - start < 95, "Silent effect replay timed out")
                text = file(log, 2_000_000).decode(errors="replace")
                need("MAGS_SOUND_ABORT" not in text and "panicked at" not in text, "Desktop refused the replay")
                if READY in text.splitlines() and not seen:
                    seen = True
                    if observe:
                        observe(app.pid)
                time.sleep(.08)
            need(app.returncode == 0 and seen, "No live capture marker or failed desktop")
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=8)
    rows = verify(file(log, 2_000_000).decode())
    need(binary_pin(binary) == pin and snapshot(lab) == baseline, "Executable or disposable project changed")
    prefs = lab / "Library/Preferences/gamedev-studio/editor-tools.json"
    need(json.loads(file(prefs, 1 << 20), object_pairs_hook=unique)
         == dict(favorites=[], recent=[TOOL]), "Unexpected recent tool history")
    need(file(capture, 16 << 20) == file(lab / "Library/AgentBridge/shots/snapshot.png", 16 << 20),
         "Scene source changed")
    proof = dict(scope="Offline GPUI, local raw and mastered signals, silent waveform comparison", binarySha256=pin,
                 observations=rows, projectUnchanged=True, playbackRequested=False,
                 staged=False, sent=False, editInvalidated=True)
    with (out / "verified.json").open("x") as stream:
        json.dump(proof, stream, indent=2)
        stream.write("\n")
    print("PASS silent effect preview, two takes, seed pin, invalidation and raw / mastered comparison")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("capture", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--hold-ms", type=int, default=4000)
    run(parser.parse_args())
