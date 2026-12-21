"""Replay Outputs UV controls in a new, disconnected GPUI lab.

    python3 -Bu model_uv.py NEW_OUT --model after.glb --binary DEBUG_APP --capture PID_PNG_HELPER [--maps]

The capture helper must scope by process ID and write its second argument
as a fresh PNG. Neither the desktop nor the helper receives the source path.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import time

from review_inputs import need

HASH = "6946f3d61f5f7380afb82656309f1b211e26ece2e36a3705de0db0a699591597"
STEPS = ["orbit", "uv0", "flag", "unflag", "uv1", "return", "finish"]
MODES = ["model", "model", "uv0", "uv0", "uv0", "uv1", "model"]
FRAMES = ["uv0", "flagged", "uv1", "model"]


def model_bytes(path):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_size == 26320,
         "Expected a regular pinned Lantern GLB")
    data = path.read_bytes()
    need(hashlib.sha256(data).hexdigest() == HASH, "The reviewed Lantern bytes changed")
    return data


def counts(blob):
    """Independently read the two typed, non-indexed UV streams of this exact fixture."""
    length = struct.unpack_from("<I", blob, 12)[0]
    doc = json.loads(blob[20:20+length])
    data = blob[28+length:]
    mesh, = doc["meshes"]
    primitive, = mesh["primitives"]
    need("indices" not in primitive and doc["images"][0]["mimeType"] == "image/png",
         "Expected the embedded textured triangle list")
    result = []
    for i, (fmt, factor) in enumerate((("<ff", 1), ("<HH", 65535))):
        accessor = doc["accessors"][primitive["attributes"][f"TEXCOORD_{i}"]]
        view = doc["bufferViews"][accessor["bufferView"]]
        start = view["byteOffset"] + accessor.get("byteOffset", 0)
        uv = [(u/factor, v/factor) for u, v in struct.iter_unpack(fmt, data[start:start+view["byteLength"]])]
        need(len(uv) == accessor["count"] == 672 and accessor.get("normalized", False) is bool(i),
             "Expected a complete 224-face UV set")
        tiled = collapsed = 0
        for a, b, c in zip(uv[::3], uv[1::3], uv[2::3]):
            tiled += any(not -1e-4 <= k <= 1.0001 for pair in (a, b, c) for k in pair)
            collapsed += abs((b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0])) <= 1e-12
        result.append([collapsed, tiled])
    need(result == [[3, 4], [0, 0]], "Unexpected independent UV diagnostics")
    return result


def vector(v, n):
    return isinstance(v, list) and len(v) == n and all(
        type(x) in (float, int) and math.isfinite(x) for x in v)


def verify(log):
    lines = log.splitlines()
    need(not any(s in log for s in ("MAGS_UV_BLOCKED", "MAGS_INPUT_", "MAGS_RECEIPT ",
                                    "MAGS_OUTPUT ", "panicked at")), "Blocked or unrelated input")
    rows, sequence = [], []
    for line in lines:
        if line.startswith("MAGS_UV "):
            row = json.loads(line[8:])
            rows.append(row)
            sequence.append(row["before"])
        elif line.startswith("MAGS_UV_CAPTURE "):
            sequence.append("capture-" + line.split(" ", 1)[1])
        elif line.startswith("MAGS_UV"):
            need(line == "MAGS_UV_DONE", "Unexpected UV marker")
            sequence.append("done")
    need(sequence == ["orbit", "uv0", "capture-uv0", "flag", "capture-flagged", "unflag",
                      "uv1", "capture-uv1", "return", "capture-model", "finish", "done"]
         and [r["before"] for r in rows] == STEPS, "Missing, repeated or reordered event")
    for i, row in enumerate(rows):
        sample, mode = row["sample"], MODES[i]
        need(row["sha"] == HASH and row["sameLoad"] is True and sample["mode"] == mode
             and sample["flagged"] is (i == 3) and vector(row["window"], 2)
             and row["window"] == rows[0]["window"] and vector(sample["orbit"], 3),
             f"Unexpected source, window, orbit or mode before {STEPS[i]}")
        hits = sample["hits"]
        required = ["model", "uv0", "uv1"]
        if mode == "model":
            required.append("canvas")
        else:
            need(sample["mapped"] == sample["faces"] == 224 and sample["partial"] is False
                 and sample["skipped"] is False, "Missing or partial UV mapping")
            expected = (3, 4) if mode == "uv0" else (0, 0)
            need((sample["collapsed"], sample["tiled"]) == expected, "Wrong diagnostics on selected UV set")
            if mode == "uv0":
                required.append("flagged")
            else:
                need(not hits.get("flagged"), "Flagged control active on clean UV1")
        for tag in required:
            rect = hits.get(tag)
            need(vector(rect, 4), f"Unpainted {tag} before {STEPS[i]}")
            x, y, w, h = rect
            need(min(x, y) >= 0 and min(w, h) >= 10 and x+w <= row["window"][0]+1
                 and y+h <= row["window"][1]+1, "Clipped control")
        need(len({tuple(hits[tag]) for tag in required}) == len(required), "Aliased control bounds")
    initial, moved = (r["sample"]["orbit"] for r in rows[:2])
    need(abs(moved[0]-initial[0]-24) < .001 and abs(moved[1]-initial[1]-6) < .001
         and moved[2] == initial[2] > 0 and all(r["sample"]["orbit"] == moved for r in rows[2:]),
         "Model orbit did not move and stay identical through the UV round trip")
    return rows


def screenshot(path):
    need(path.is_file() and path.resolve(strict=True) == path and 1000 < path.stat().st_size < 32*1024**2,
         "Missing or oversized native screenshot")
    data = path.read_bytes()
    need(data[:8] == b"\x89PNG\r\n\x1a\n" and data[12:16] == b"IHDR" and data[-8:-4] == b"IEND",
         "Expected a complete PNG capture")
    w, h = struct.unpack_from(">II", data, 16)
    need(w >= 600 and h >= 360, "Unexpected capture dimensions")
    return dict(width=w, height=h, sha256=hashlib.sha256(data).hexdigest())


def run(args):
    source, out = args.model.absolute(), args.out.absolute()
    binary, capture = (p.resolve(strict=True) for p in (args.binary, args.capture))
    blob = model_bytes(source)
    diagnostics = counts(blob)
    maps = getattr(args, "maps", False)
    levels = getattr(args, "levels", False)
    need(not (levels and maps), "Use one comparison scenario")
    if levels:
        import model_levels
        preview = model_levels.derivative(blob)
        pin, frames_requested = model_levels.HASH, model_levels.FRAMES
        need(len(preview) == model_levels.SIZE and hashlib.sha256(preview).hexdigest() == pin, "Wrong LOD fixture")
    elif maps:
        import model_maps
        preview = model_maps.derivative(blob)
        pin = model_maps.HASH
        frames_requested = model_maps.FRAMES
        need(len(preview) == model_maps.GLB_BYTES and hashlib.sha256(preview).hexdigest() == pin, "Wrong material fixture")
    else:
        preview, pin, frames_requested = blob, HASH, FRAMES
    need(all(p.is_file() and os.access(p, os.X_OK) for p in (binary, capture))
         and out == out.resolve() and not out.is_relative_to(source.parent), "Use fresh isolated output and executables")
    out.mkdir(mode=0o700)
    home, lab = out / "home", out / "Lab"
    home.mkdir()
    (lab / "Assets").mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-model-uv"):
        (lab / marker).touch(exist_ok=False)
    copy = lab / "Assets/Lantern.glb"
    with copy.open("xb") as f:
        f.write(preview)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(home),
               XDG_CONFIG_HOME=str(home / "preferences"), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_INPUT="outputs", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_MODEL_UV="1", MAGS_DISABLE_STREAM="1")
    if levels:
        (lab / ".mags-model-levels").touch(exist_ok=False)
        env["MAGS_CHECK_MODEL_LEVELS"] = "1"
    if maps:
        (lab / ".mags-model-maps").touch(exist_ok=False)
        env["MAGS_CHECK_MODEL_MAPS"] = "1"
    log = out / "input.log"
    frames = {}
    with log.open("xb") as output, (out / "capture.log").open("xb") as screen, subprocess.Popen(
            [binary], cwd=out, env=env, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT) as app:
        try:
            deadline = time.monotonic() + 90
            while app.poll() is None:
                need(time.monotonic() < deadline, "Timed out waiting for UV input")
                names = [line.split(" ", 1)[1] for line in log.read_text().splitlines()
                         if line.startswith("MAGS_UV_CAPTURE ")]
                need(names == frames_requested[:len(names)], "Unexpected frame request")
                if len(names) > len(frames):
                    name = names[-1]
                    target = out / f"{name}.png"
                    need(not os.path.lexists(target), "Old capture")
                    subprocess.run([capture, str(app.pid), target], check=True, timeout=7, cwd=out,
                                   env={k: env[k] for k in ("PATH", "LANG", "HOME")}, stdin=subprocess.DEVNULL,
                                   stdout=screen, stderr=subprocess.STDOUT)
                    frames[name] = screenshot(target)
                    need(app.poll() is None, "Desktop closed before capture")
                    (lab / f".captured-{name}").touch(exist_ok=False)
                time.sleep(.03)
        finally:
            if app.poll() is None:
                app.kill()
    need(app.returncode == 0 and list(frames) == frames_requested
         and len({f["sha256"] for f in frames.values()}) == len(frames_requested)
         and len({(f["width"], f["height"]) for f in frames.values()}) == 1, "Missing or repeated window capture")
    if levels:
        rows = model_levels.verify(log.read_text(), vector)
    else:
        rows = model_maps.verify(log.read_text(), vector) if maps else verify(log.read_text())
    need(model_bytes(source) == blob and copy.resolve(strict=True) == copy and copy.is_file()
         and copy.stat().st_size == len(preview) and copy.read_bytes() == preview
         and list((lab / "Assets").iterdir()) == [copy]
         and not (lab / "ProjectSettings").exists(), "Model or fixture changed")
    with (out / "verified.json").open("x") as proof:
        scope = "native GPUI, offline GLB with synthetic material maps" if maps else "native GPUI, offline GLB copy"
        if levels:
            scope = "native GPUI, disconnected GLB with synthetic named detail levels"
        json.dump(dict(scope=scope, sha256=pin, sourceSha256=HASH, observations=rows,
                       frames=frames, collapsedAndTiled=diagnostics), proof, indent=2)
    if levels:
        print("PASS GPUI detail levels · all, fine, coarse, all · orbit held")
    elif maps:
        print("PASS GPUI material maps · 12 observations · 7 captures · 5 exact channel buffers · orbit restored")
    else:
        print("PASS GPUI UV preview · 7 observations · 4 window captures · original orbit restored")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--levels", action="store_true", help="Exercise the two named levels at one camera pose")
    parser.add_argument("--maps", action="store_true", help="Exercise a pinned derivative with two materials")
    for option in ("model", "binary", "capture"):
        parser.add_argument("--" + option, type=Path, required=True)
    run(parser.parse_args())
