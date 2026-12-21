"""Click Align to key on linked speech and an animation limit in a fresh, disconnected GPUI storyboard."""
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

PREFIX = "MAGS_CUE_ALIGN"
SEED = '''id = "beacon"
camera_keys = [
  {t=0.117, offset=[1,2,3]}, {t=0.5837, offset=[2,3,4]},
  {t=1.1, offset=[3,4,5]}, {t=1.753, offset=[4,5,6]}, {t=2.5, offset=[5,6,7]},
]'''
# State immediately before each native input. Letter codes group unchanged poses.
STEPS = [
    ("voice", "Audio", "-", 0, 0),
    ("edit-voice", 0, "-", 0, 0),
    ("show-voice", 8, "V", 0, 0),
    ("blocked", 9, "V", 0, 0),
    ("next-key", 10, "V", 0, 0),
    ("voice-preview", None, "K", 1, 0),
    ("undo", "ctrl-z", "K", 1, 0),
    ("redo", "ctrl-shift-z", "V", 0, 1),
    ("return", 9, "K", 1, 0),
    ("discard-voice", "escape", "V", 2, 0),
    ("animation", "Animation", "-", 0, 0),
    ("edit-motion", 0, "-", 0, 0),
    ("length", 1, "M", 0, 0),
    ("show-motion", 8, "L", 0, 0),
    ("earlier-end", 9, "L", 0, 0),
    ("motion-preview", None, "E", 1, 0),
    ("undo-limit", "ctrl-z", "E", 1, 0),
    ("redo-limit", "ctrl-shift-z", "L", 0, 1),
    ("start", 1, "E", 1, 0),
    ("later-start", 10, "S", 1, 0),
    ("discard-motion", "escape", "T", 2, 0),
    ("finish", None, "-", 0, 0),
]
# Extra pre-input states for --key-lane. The second key is projected to
# 2.984 s in the plan but must open at the exact source value, 0.5837 s.
# All three events at 2.517 stay in ordinary dialogue/audio/signal order.
LANE = [
    ("lane-hit", "key-tick", 3.3, "Animation", None),
    ("lane-preview", None, 2.984, None, 1),
    ("lane-next", 29, 2.984, None, 1),
    ("lane-back", 28, 3.5, None, 2),
    ("lane-open", 8, 2.984, None, 1),
    ("lane-editor", None, 2.984, None, 1),
    ("lane-close", "escape", 2.984, None, 1),
    ("lane-first", 28, 2.984, None, 1),
    ("lane-cue", "down", 2.517, None, 0),
    ("lane-frame", "right", 2.517, "Dialogue", None),
    ("lane-finish", None, 76/30, None, None),
]
# local cue time, cap, inspected boundary, previous and next allowed keys, aligned index
VALUES = {
    "V": (.117, None, 2.517, None, 2.984, 1),
    "K": (.5837, None, 2.984, 2.517, 3.5, 2),
    "M": (.9, 1.3, 3.3, 2.984, 3.5, None),
    "L": (.9, 1.3, 4.6, 4.153, 4.9, None),
    "E": (.9, .853, 4.153, 3.5, 4.9, 4),
    "S": (.9, .853, 3.3, 2.984, 3.5, None),
    "T": (1.1, .853, 3.5, 2.984, 4.153, 3),
}
KEYS = [dict(t=t, offset=[x, x+1, x+2]) for t, x in
        [(0, 1), (.517, 1), (.984, 2), (1.5, 3), (2.153, 4), (2.9, 5), (5.4, 5)]]
CAPTURE = ("voice-preview", "motion-preview")


def parse(log):
    need(log.stat().st_size < 2**22, "Oversized cue log")
    lines = [s for s in log.read_text().splitlines() if s.startswith(PREFIX)]
    need(lines and lines[-1] == PREFIX+"_DONE" and all(s.startswith(PREFIX+" ") for s in lines[:-1]),
         "Missing or interrupted alignment replay")
    return [json.loads(s.removeprefix(PREFIX+" ")) for s in lines[:-1]]


def verify(rows, key_lane=False):
    expected = STEPS + (LANE if key_lane else [])
    need(len(rows) == len(expected), "Expected every cue and motion observation exactly once")
    for i, (row, (step, action, state, undo, redo)) in enumerate(zip(rows, expected)):
        need(row["before"] == step and type(row["action"]) is type(action) and row["action"] == action,
             "Wrong action order")
        need(row["scene"] is True and row["windowActive"] is True and row["shot"] == int(i > 0)
             and row["keys"] == KEYS and row["light"] == 2.517, f"Changed camera, light or Scene at {step}")
        window, xy = row["viewport"], row["xy"]
        need(vector(window, 2) and window == rows[0]["viewport"], "Changed window")
        if type(action) is int or action in ("Audio", "Animation", "key-tick"):
            need(vector(xy, 2) and 10 < xy[0] < window[0]-10 and 10 < xy[1] < window[1]-35,
                 f"Unreachable button at {step}")
        else:
            need(xy is None, f"Unexpected pointer event at {step}")
        if i >= len(STEPS):
            _, _, position, selected, slot = LANE[i-len(STEPS)]
            key = None if slot is None else [1, slot, position, (.117, .5837, 1.1)[slot],
                                             [slot+1, slot+2, slot+3]]
            editor = None
            if step in ("lane-editor", "lane-close"):
                editor = dict(shot=1, index=1, cursor=.5837, offset=[2,3,4], undo=0, redo=0,
                              custom=True, dirty=False, review=False, exact=False, drag=False)
            need(row["draft"] is None and row["key"] == key and row["editor"] == editor
                 and row["selected"] == selected and row["voice"] == row["line"] == 2.517
                 and row["motion"] == 3.3 and row["duration"] == 1.3
                 and math.isclose(row["position"], position, rel_tol=0., abs_tol=1e-9),
                 f"Wrong source key, camera editor, simultaneous cue or frame at {step}")
            continue
        need(row.get("key") is None and row.get("editor") is None, f"Unexpected camera selection at {step}")
        voice = 2.984 if state == "K" else 2.517
        motion = 3.5 if state == "T" else 3.3
        limit = .853 if state in ("E", "S", "T") else 1.3
        lane = None if not i else "Audio" if i <= 10 else "Animation"
        need(row["voice"] == row["line"] == voice and row["motion"] == motion
             and row["selected"] == lane and row["duration"] == limit
             and row["position"] == (0 if not i else voice if i <= 10 else motion),
             f"Incorrect draft or selected cue at {step}")
        d = row["draft"]
        if state == "-":
            need(d is None, f"Draft survived cancellation at {step}")
            continue
        start, cap, time_s, previous, later, key = VALUES[state]
        need(d["undo"] == undo and d["redo"] == redo and d["dirty"] is (state in ("K", "E", "S", "T"))
             and d["keys"] is (3 <= i <= 9 or 14 <= i <= 20)
             and d["length"] is (13 <= i <= 18), f"Stale history or edit mode at {step}")
        need(d["times"] == [start, cap] and math.isclose(d["at"], time_s, rel_tol=0., abs_tol=1e-9)
             and d["previous"] == previous and d["next"] == later, f"Wrong boundary or neighbor at {step}")
        expected = f"Timeline {time_s:.3f} s · "
        if key:
            expected += f"Camera key {key}/5 · Subject XYZ {key:.2f}, {key+1:.2f}, {key+2:.2f}"
        else:
            expected += "5 camera keys in shot"
        need(d["guide"] == expected, f"Wrong camera guide at {step}")


def run(args):
    os.umask(0o077)
    inputs = (args.approach, args.beacon, Path(__file__).parent/"storyboard/pier-lights.toml")
    capture, binary = (f.resolve(strict=True) for f in (args.capture, args.binary))
    need(not os.path.lexists(args.output) and args.output.absolute() == args.output.resolve()
         and all(f.is_file() and not f.is_symlink() and f.stat().st_size <= 16*1024*1024 for f in inputs)
         and all(p.is_file() and os.access(p, os.X_OK) for p in (binary, capture)) and binary != capture,
         "Use two local storyboard images, a new output path and the scoped native capture helper")
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(data.find(b"MAGS_CUE_ALIGN_DONE") >= 0, "Missing the disconnected cue alignment check")
        if args.key_lane:
            need(data.find(b"MAGS_CUE_LANE") >= 0 and data.find(b".mags-cue-lane") >= 0,
                 "Missing the disconnected storyboard key check")
    captures = CAPTURE + (("lane-preview", "lane-editor") if args.key_lane else ())
    originals = [revision(f) for f in inputs]
    binary, out, root, script, env = prepare(args)
    body = script.read_text()
    need(body.count('id = "beacon"') == 1 and "camera_keys" not in body, "Unexpected fixture script")
    script.write_text(body.replace('id = "beacon"', SEED))
    for name in (".mags-trim-test", ".mags-cue-align"):
        (root/name).touch(exist_ok=False)
    env.update(MAGS_STORY_TRIM="1", MAGS_CUE_ALIGN="1", MAGS_CHECK_DRAW="1", MAGS_CAMERA_PREVIEW_SECONDS="6")
    if args.key_lane:
        (root/".mags-cue-lane").touch(exist_ok=False)
        env["MAGS_CUE_LANE"] = "1"
    log = out/"input.log"
    before, saved, frames = snapshot(root), revision(script), {}
    with log.open("x") as stream, (out/"capture.log").open("x") as screen, subprocess.Popen(
            [binary], cwd=out, env=env, stdin=subprocess.DEVNULL, stdout=stream, stderr=subprocess.STDOUT) as app:
        try:
            deadline = time.monotonic() + (110 if args.key_lane else 75)
            while app.poll() is None:
                need(time.monotonic() < deadline and revision(script) == saved,
                     "Replay timed out or the script changed during review")
                if len(frames) < len(captures):
                    stage = captures[len(frames)]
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
    need(app.returncode == 0 and list(frames) == list(captures)
         and len({f["sha256"] for f in frames.values()}) == len(captures)
         and len({(f["width"], f["height"]) for f in frames.values()}) == 1, "Missing native preview")
    rows = parse(log)
    verify(rows, args.key_lane)
    need(not any(f.is_symlink() for f in root.rglob("*")) and snapshot(root) == before
         and revision(script) == saved and originals == [revision(f) for f in inputs], "Originals or fixture changed")
    with (out/"verified.json").open("x") as proof:
        json.dump(dict(scope="Disconnected GPUI, silent script draft only", samples=rows,
                       scriptSha256=hashlib.sha256(saved[1]).hexdigest(), frames=frames,
                       sourceUnchanged=True), proof, indent=2)
    print(f"PASS {len(rows)} GPUI observations · voice + dialogue · animation start and limit"
          + (" · storyboard camera keys" if args.key_lane else "") + " · no saved changes")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("approach", "beacon", "output"):
        cli.add_argument(name, type=Path)
    cli.add_argument("--binary", type=Path, required=True)
    cli.add_argument("--capture", type=Path, required=True)
    cli.add_argument("--key-lane", action="store_true", help="Also inspect authored camera keys in the storyboard")
    run(cli.parse_args())
