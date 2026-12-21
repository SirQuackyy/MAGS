"""Opt-in silent GPUI shot loop. Inspect saved boards, an exact cut, and a missing still."""
import argparse
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import subprocess
import time

from model_uv import screenshot, vector
from review_inputs import need
from story_camera import revision
from story_scrub import prepare, snapshot

PREFIX = "MAGS_SHOTS"
CAPTURE = ("boards", "empty")
# Each row describes state immediately before the action. The second shot
# starts at 2.417 s, inside frame 72. Its blend starts 400 ms earlier.
STEPS = [
    ("show", 23, 0, 0), ("second", 26, 0, 0),
    ("boards", None, 1, 2.417), ("frame", "right", 1, 2.417),
    ("back-to-cut", 26, 1, 73 / 30), ("loop", 24, 1, 2.417),
    ("start", None, 1, None), ("near-end", None, 1, None),
    ("wrapped", None, 1, None), ("pause", 24, 1, None),
    ("settled", None, 1, None), ("missing", 27, 1, None),
    ("empty", None, 2, 7.417), ("first", 25, 2, 7.417),
    ("names", 23, 0, 0), ("finish", None, 0, 0),
]
WINDOWS = {"start": (590, 1450), "near-end": (4260, 4900),
           "wrapped": (5510, 6070), "pause": (6220, 7050)}


def parse(log):
    need(log.stat().st_size < 2**22, "Oversized filmstrip log")
    lines = [s for s in log.read_text().splitlines() if s.startswith(PREFIX)]
    need(lines and lines[-1] == PREFIX+"_DONE" and all(s.startswith(PREFIX+" ") for s in lines[:-1]),
         "Missing or interrupted filmstrip replay")
    return [json.loads(s.removeprefix(PREFIX+" ")) for s in lines[:-1]]


def verify(rows):
    need(len(rows) == len(STEPS), "Incomplete filmstrip observations")
    for i, (row, (name, action, shot, at)) in enumerate(zip(rows, STEPS)):
        need(row["before"] == name and type(row["action"]) is type(action) and row["action"] == action,
             "Unexpected native input")
        need(row["windowActive"] is True and row["scene"] is True and row["draft"] is False
             and row["mix"] is False and row["boards"] == [True, True, False]
             and row["strip"] is (name not in ("show", "finish")) and row["shot"] == shot,
             f"Wrong board, mode or focus at {name}")
        viewport, xy = row["viewport"], row["xy"]
        need(vector(viewport, 2) and viewport == rows[0]["viewport"], "Window changed")
        if type(action) is int:
            need(vector(xy, 2) and 10 < xy[0] < viewport[0]-10 and 10 < xy[1] < viewport[1]-35,
                 f"Control is clipped at {name}")
        else:
            need(xy is None, "Unexpected pointer target")
        marker = name in ("boards", "frame", "loop", "empty", "first", "names", "finish")
        need(row["lane"] == ("Camera" if marker else None), f"Wrong selection at {name}")
        frame, position, elapsed = row["frame"], row["time"], row["elapsedMs"]
        need(type(frame) is int and row["repeat"] is (name in WINDOWS), f"Wrong loop state at {name}")
        if name in WINDOWS:
            lo, hi = WINDOWS[name]
            need(type(elapsed) is int and lo <= elapsed <= hi, f"Missing clock witness at {name}")
            clock = 2.417 + (elapsed % 5000)/1000
            need(2.417 <= position < 7.417 and -.002 <= clock-position <= .28,
                 f"Loop stalled, ran ahead or flashed another shot at {name}")
        else:
            need(elapsed is None, f"Clock survived pause at {name}")
        if at is None:
            need(math.isclose(position, frame/30, abs_tol=1e-9, rel_tol=0), f"Off-grid playback at {name}")
            if name in ("settled", "missing"):
                need(frame == rows[9]["frame"], "Pause did not freeze the frame")
        else:
            need(frame == math.floor(at*30+1e-8) and math.isclose(position, at, abs_tol=1e-9, rel_tol=0),
                 f"Missed exact cut or next frame at {name}")
    need(rows[13]["xy"][0] < rows[1]["xy"][0] < rows[11]["xy"][0]
         and rows[5]["xy"][0] < rows[13]["xy"][0], "Cards or gutter did not occupy distinct slots")
    need(rows[7]["frame"] > rows[6]["frame"] and rows[8]["frame"] < rows[7]["frame"]
         and rows[9]["frame"] > rows[8]["frame"], "No observed wrap and forward progress")


def run(args):
    os.umask(0o077)
    inputs = (args.approach, args.beacon, Path(__file__).parent/"storyboard/pier-lights.toml")
    capture, binary = (f.resolve(strict=True) for f in (args.capture, args.binary))
    need(not os.path.lexists(args.output) and args.output.absolute() == args.output.resolve()
         and all(f.is_file() and not f.is_symlink() and f.stat().st_size <= 16*1024*1024 for f in inputs)
         and all(p.is_file() and os.access(p, os.X_OK) for p in (binary, capture)) and binary != capture,
         "Use two local storyboard images, a new output path and the scoped native capture helper")
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(all(data.find(s) >= 0 for s in (b"MAGS_SHOTS_DONE", b"MAGS_SHOT_REPLAY", b".mags-shot-replay")),
             "Missing the disconnected filmstrip driver")
    originals = [revision(f) for f in inputs]
    binary, out, root, script, env = prepare(args)
    body = script.read_text()
    need(body.count("duration = 2.4\n") == 1, "Unexpected storyboard source")
    script.write_text(body.replace("duration = 2.4\n", "duration = 2.417\n"))
    for name in (".mags-trim-test", ".mags-shot-replay"):
        (root/name).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_SHOT_REPLAY="1", MAGS_CHECK_DRAW="1")
    log = out/"input.log"
    before, saved, frames = snapshot(root), revision(script), {}
    with log.open("x") as stream, (out/"capture.log").open("x") as screen, subprocess.Popen(
            [binary], cwd=out, env=env, stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT) as app:
        try:
            deadline = time.monotonic() + 70
            while app.poll() is None:
                need(time.monotonic() < deadline and revision(script) == saved,
                     "Filmstrip timed out or the script changed")
                if len(frames) < len(CAPTURE):
                    stage = CAPTURE[len(frames)]
                    lines = [s for s in log.read_text().splitlines(keepends=True)
                             if s.startswith(PREFIX+" ") and s.endswith("\n")]
                    if lines and json.loads(lines[-1].removeprefix(PREFIX+" "))["before"] == stage:
                        path = out/(stage+".png")
                        need(not os.path.lexists(path) and app.poll() is None, "Stale capture")
                        subprocess.run([capture, str(app.pid), path], check=True, timeout=5, cwd=out,
                                       env={k: env[k] for k in ("PATH", "HOME", "LANG")},
                                       stdin=subprocess.DEVNULL, stdout=screen, stderr=subprocess.STDOUT)
                        frames[stage] = screenshot(path)
                        need(app.poll() is None and log.read_text().count(PREFIX+" ") == len(lines),
                             "Desktop advanced during capture")
                time.sleep(.06)
        finally:
            if app.poll() is None:
                app.kill()
    need(app.returncode == 0 and list(frames) == list(CAPTURE)
         and len({f["sha256"] for f in frames.values()}) == 2
         and len({(f["width"], f["height"]) for f in frames.values()}) == 1, "Missing native preview")
    rows = parse(log)
    verify(rows)
    need(not any(f.is_symlink() for f in root.rglob("*")) and snapshot(root) == before
         and revision(script) == saved and originals == [revision(f) for f in inputs], "Source changed")
    with (out/"verified.json").open("x") as proof:
        json.dump(dict(scope="Disconnected GPUI, saved stills and silent timing only", samples=rows,
                       scriptSha256=hashlib.sha256(saved[1]).hexdigest(), frames=frames,
                       sourceUnchanged=True), proof, indent=2)
    print("PASS 16 GPUI filmstrip observations · exact cut · loop and pause · missing board · no saved changes")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--capture", type=Path, required=True)
    run(cli.parse_args())
