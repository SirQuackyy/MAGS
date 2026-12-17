"""Offline GPUI replay of a verified lighting_settings.py --matched-exposure capture."""
import argparse
import hashlib
import io
import json
import math
import mmap
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import time

from PIL import Image, ImageChops
from lighting_settings import exposure_evidence
from lighting_sun import NORTH, need


# Each row is observed before its action.
STEPS = [
    ("drag", 7, True, False, .5),
    ("as-applied", 1, True, False, .31),
    ("heat", 5, False, False, .31),
    ("fixed", 0, False, True, .31),
    ("before", 2, True, True, .31),
    ("after", 4, True, False, 1.),
    ("wipe", 3, True, False, 0.),
    ("finish", 7, True, False, .5),
]
SIDES = ("before", "after", "fixed-before", "fixed-after")


def sha(data):
    return hashlib.sha256(data).hexdigest()


def bounded(path, limit=3_000_000):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_nlink == 1
         and path.stat().st_size <= limit, "Linked or oversized evidence")
    with path.open("rb") as f:
        data = f.read(limit + 1)
    need(0 < len(data) <= limit, "Unexpected evidence length")
    return data


def pair(a, b):
    diff = ImageChops.difference(a, b).split()
    maximum = ImageChops.lighter(ImageChops.lighter(*diff[:2]), ImageChops.lighter(*diff[2:]))
    return dict(left=sha(a.tobytes("raw", "BGRA")), right=sha(b.tobytes("raw", "BGRA")),
                pct=100 * sum(maximum.histogram()[9:]) / (960 * 540))


def source(folder):
    receipt = bounded(folder / "verified.json", 16_384)
    proof = json.loads(receipt)
    fixed = proof.get("matchedExposure")
    need(isinstance(fixed, dict) and fixed.get("selectedCamera") is True and proof["scene"] == NORTH
         and all(proof[k] is True for k in ("appliedSaved", "cleanAfterUpdate", "staleFrameRefused",
                                             "duplicateFrameRefused", "dirtyRestoreRejected", "restoredExactly"))
         and proof["restoreSaved"] is False and proof["appliedDirty"] is False
         and re.fullmatch("[a-f0-9]{64}", fixed["projection"])
         and re.fullmatch("[a-f0-9]{64}", proof["comparisonCamera"]), "Missing verified camera comparison")
    hashes = dict(zip(SIDES, (proof["beforeFrame"], proof["afterFrame"], fixed["fixedBefore"], fixed["fixedAfter"])))
    frames, pixels = {}, []
    for side in SIDES:
        data = bounded(folder / (side + ".png"))
        need(sha(data) == hashes[side], "Frame changed since the verified capture")
        with Image.open(io.BytesIO(data)) as im:
            need(im.size == (960, 540) and im.format == "PNG", "Unexpected comparison image")
            pixels.append(im.convert("RGBA"))
        frames[side] = data
    measures = exposure_evidence(*frames.values())
    need(all(measures[key] == fixed[key] for key in measures), "Stored exposure measurements changed")
    manifest = dict(hashes, scene=NORTH, selectedCamera=True, projection=fixed["projection"],
                    camera=proof["comparisonCamera"], receipt=sha(receipt))
    return manifest, frames, {False: pair(*pixels[:2]), True: pair(*pixels[2:])}


def prepare(folder, out):
    manifest, frames, pairs = source(folder)
    need(not os.path.lexists(out) and out.resolve() == out and out.parent.is_dir() and
         not out.is_relative_to(folder), "Use a fresh, separate output directory")
    for ancestor in out.parents:
        need(not any(os.path.lexists(ancestor / name) for name in (".mags-disposable", "ProjectSettings", "Assets")),
             "Keep the offline replay outside all projects")
    out.mkdir(mode=0o700)
    root = out / "Lab"
    shots = root / "Library/AgentBridge/shots"
    shots.mkdir(parents=True)
    (root / ".mags-disposable").touch(exist_ok=False)
    nonce = secrets.token_hex(16)
    data = json.dumps(dict(manifest, nonce=nonce)).encode()
    (root / ".mags-comparison").write_bytes(data)
    for side, content in frames.items():
        with (shots / f"{nonce}-{side}.png").open("xb") as f:
            f.write(content)
    return root, sha(data), manifest, pairs


def snapshot(root):
    result = {}
    for item in root.rglob("*"):
        need(not item.is_symlink(), "Unexpected linked lab entry")
        result[str(item.relative_to(root))] = ("directory" if item.is_dir()
            else "marker" if item.name == ".mags-disposable" and item.stat().st_size == 0
            else sha(bounded(item)))
    return result


def verify(text, pid, pairs):
    rows = [line for line in text.splitlines() if line.startswith("MAGS_PRESET_")]
    need(len(rows) == len(STEPS) + 2 and rows[2] == f"MAGS_PRESET_PREVIEW {pid}"
         and rows[-1] == "MAGS_PRESET_DONE" and "MAGS_QA_FORBIDDEN" not in text
         and "panicked at" not in text, "Missing, extra or failed observations")
    trace = [json.loads(line.removeprefix("MAGS_PRESET_OBSERVE ")) for line in rows
             if line.startswith("MAGS_PRESET_OBSERVE ")]
    need(len(trace) == len(STEPS), "Incomplete comparison replay")
    heat = {}
    for state, (step, slot, fixed, changes, split) in zip(trace, STEPS):
        need(state["step"] == step and state["slot"] == slot and state["fixed"] is fixed
             and state["heat"] is changes and state["offline"] is True and state["dragging"] is False
             and abs(state["split"] - split) < .005, f"Incorrect control state at {step}")
        expected = pairs[fixed]
        need(all(state[k] == expected[k] for k in ("left", "right"))
             and abs(state["pct"] - expected["pct"]) < .001
             and re.fullmatch("[0-9a-f]{64}", state["heatmap"])
             and heat.setdefault(fixed, state["heatmap"]) == state["heatmap"], f"Wrong image pair at {step}")
        left, top, right, bottom = state["mask"]
        a, b, c, d = state["picture"]
        x, y = state["from"]
        u, v = state["to"]
        need(all(type(n) in (float, int) and math.isfinite(n) and 0 <= n < 32768
                 for n in (left, top, right, bottom, a, b, c, d, x, y, u, v))
             and left + 3 < u <= x < right - 3 and top + 3 < y == v < bottom - 3
             and c-a > 100 and d-b > 54, f"Clipped or invalid target at {step}")
        if slot == 7:
            need(abs(x - (a+c)/2) < 1 and abs(y - (b+d)/2) < 1
                 and abs(u - (a+(c-a)*(.31 if step == "drag" else .5))) < 1, "Unmeasured divider gesture")
        else:
            need(u == x, "Unexpected extra drag")
        if step == "as-applied":
            need(left <= a < c <= right and top <= b < d <= bottom, "Preview clipped")
    need(len(set(heat.values())) == 2, "The heatmap did not change with exposure mode")
    return dict(observations=len(trace), clicks=6, drag=.31, source="Offline GPUI · verified saved captures",
                studioOpened=False, editorWrites=0, saves=0, desktopPid=pid,
                asApplied=pairs[False], matched=pairs[True])


def run(folder, output, binary, hold, capture=None):
    need(sys.platform == "darwin" and 0 <= hold <= 15, "Use the local Mac debug build")
    binary = binary.resolve(strict=True)
    if capture:
        capture = capture.resolve(strict=True)
        need(capture.is_file() and os.access(capture, os.X_OK) and hold >= 3, "Use a PID capture helper and --hold 5")
    with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        need(all(image.find(s) >= 0 for s in (b"MAGS_PRESET_REPLAY", b"MAGS_PRESET_MANIFEST",
                                              b"MAGS_PRESET_PREVIEW", b"MAGS_PRESET_DONE")),
             "Use the development binary with the matched lighting replay")
        executable = sha(image)
    out, folder = output.absolute(), folder.absolute()
    root, pin, manifest, pairs = prepare(folder, out)
    before = snapshot(root)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", HOME=str(out), LANG="en_US.UTF-8",
               XDG_CONFIG_HOME=str(out / "prefs"), XDG_DATA_HOME=str(out / "data"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull, GIT_ALLOW_PROTOCOL="",
               GIT_CEILING_DIRECTORIES=str(out), GIT_TERMINAL_PROMPT="0",
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(root), MAGS_EDITOR_START="lighting",
               MAGS_CHECK_INPUT="lighting-trial", MAGS_CHECK_DRAW="1", MAGS_DISABLE_STREAM="1",
               MAGS_PRESET_REPLAY="1", MAGS_PRESET_MANIFEST=pin, MAGS_PRESET_HOLD=str(hold))
    log = out / "input.log"
    preview = False
    with log.open("x") as f, subprocess.Popen([binary], cwd=out, env=env, stdout=f, stderr=subprocess.STDOUT) as app:
        try:
            end = time.monotonic() + 85 + hold
            while app.poll() is None:
                need(time.monotonic() < end and log.stat().st_size < 1_000_000, "Timed out or excessive trace")
                if not preview and f"MAGS_PRESET_PREVIEW {app.pid}" in log.read_text(errors="replace").splitlines():
                    preview = True
                    print("MAGS_PRESET_PREVIEW", app.pid, flush=True)
                    if capture:
                        target = out / "preview.png"
                        need(not os.path.lexists(target) and app.poll() is None, "Invalid capture scope")
                        subprocess.run([capture, str(app.pid), target], cwd=out, check=True, timeout=7)
                        need(target.is_file() and not target.is_symlink(), "Missing PID capture")
                time.sleep(.035)
            need(app.wait() == 0 and (not capture or preview), "Desktop failed or preview not captured")
        finally:
            if app.poll() is None:
                app.kill()
    need(snapshot(root) == before and source(folder)[0] == manifest, "Replay wrote to the lab or evidence changed")
    result = verify(log.read_text(), app.pid, pairs)
    result.update(binary=executable, comparisonCamera=manifest["camera"], sourceReceipt=manifest["receipt"],
                  unchanged=True, capture=bool(capture))
    with (out / "verified.json").open("x") as f:
        json.dump(result, f, indent=2)
    return result


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folder", type=Path, help="Completed --matched-exposure result directory")
    p.add_argument("output", type=Path)
    p.add_argument("--binary", type=Path, required=True)
    p.add_argument("--hold", type=int, choices=range(16), default=5)
    p.add_argument("--capture", type=Path, help="Optional PID-only capture executable")
    print(json.dumps(run(**vars(p.parse_args()))))
