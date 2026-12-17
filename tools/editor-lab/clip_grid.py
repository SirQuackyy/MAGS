"""One disconnected native Review pass on a generated two-clip lift, with PID-only captures."""
import argparse
from bisect import bisect_left, bisect_right
import hashlib
import json
import math
import mmap
import os
from pathlib import Path
import re
import struct
import subprocess
import time

from model_uv import screenshot, vector
from review_inputs import need


def lift():
    """Static guide rails and a moving gold carriage. All positions in metres."""
    data, views, attrs, meshes = bytearray(), [], [], []

    def floats(rows):
        axes = list(zip(*rows))
        index = len(attrs)
        chunk = b"".join(struct.pack("<" + "f"*len(row), *row) for row in rows)
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(chunk)))
        data.extend(chunk)
        attrs.append(dict(bufferView=index, componentType=5126, count=len(rows),
                          type="SCALAR" if len(axes) == 1 else "VEC3",
                          min=list(map(min, axes)), max=list(map(max, axes))))
        return index

    steel, blue, white = (.035,.064,.105), (.055,.35,.98), (.84,.94,1.)
    gold, orange = (1.,.64,.082), (1.,.29,.036)

    def mesh(name, boxes):
        vertices, colors = [], []
        triangles = (0,1,3,0,3,2,4,6,7,4,7,5,0,4,5,0,5,1,
                     2,3,7,2,7,6,0,2,6,0,6,4,1,5,7,1,7,3)
        for x, y, z, w, h, d, color in boxes:
            corners = [(x+a*w, y+b*h, z+c*d) for a in (-.5,.5) for b in (-.5,.5) for c in (-.5,.5)]
            vertices.extend(corners[n] for n in triangles)
            colors.extend([color]*len(triangles))
        attributes = dict(POSITION=floats(vertices), COLOR_0=floats(colors))
        meshes.append(dict(name=name, primitives=[dict(attributes=attributes)]))

    rails = [(0.,.06,0.,1.85,.12,1.24,steel), (0.,.14,0.,1.77,.04,1.17,blue),
             (0.,1.94,-.27,1.8,.13,.38,steel), (0.,1.95,-.06,.83,.052,.05,blue)]
    for side in (-1,1):
        rails += [(.77*side,1.,-.27,.155,1.82,.24,steel),(.77*side,1.,-.13,.06,1.8,.055,blue)]
        rails += [(.77*side,.25+.2*n,-.085,.12,.019,.034,white) for n in range(9)]
    mesh("Guide",rails)
    mesh("Carriage",[(0.,0.,0.,1.38,.15,1.04,orange),(0.,.095,0.,1.28,.06,.96,gold),
                     (0.,.205,0.,.51,.18,.39,steel),(0.,.27,.2,.34,.032,.03,white),
                     (-.51,0.,.53,.18,.05,.034,white),(.51,0.,.53,.18,.05,.034,white)])
    clips = []
    for name, times, heights in [("Lift", [0.,.05,.1,.125], [.25,.65,1.05,1.25]),
                                 ("Settle", [0.,2.125], [1.5,.4375])]:
        sampler = dict(input=floats([(t,) for t in times]), output=floats([(0.,y,0.) for y in heights]),
                       interpolation="LINEAR")
        clips.append(dict(name=name, samplers=[sampler], channels=[dict(sampler=0,target=dict(node=1,path="translation"))]))
    doc = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0,1])],
               nodes=[dict(name="Guide",mesh=0),dict(name="Carriage",mesh=1,translation=[0.,.25,0.])],
               animations=clips, meshes=meshes, buffers=[dict(byteLength=len(data))], bufferViews=views, accessors=attrs)
    body = json.dumps(doc,sort_keys=True,separators=(",",":")).encode()
    body += b" "*(-len(body)%4)
    return (struct.pack("<4sIII4s",b"glTF",2,28+len(body)+len(data),len(body),b"JSON")+body+
            struct.pack("<I4s",len(data),b"BIN\0")+data)


HASH = "81caf3f23bc7a7f5e121878564a765d7c15ca0c26bfb29115653132e28480502"
STEPS = [
    ("start-boundary", "prev"), ("first", "next"), ("second", "next"),
    ("partial", "next"), ("end-boundary", "next"), ("back", "prev"),
    ("between", "scrub"), ("forward", "next"), ("again", "scrub"),
    ("back-between", "prev"), ("switch-stale", "settle"), ("play", "play"),
    ("pause-by-step", "next"), ("held", ""), ("quarter", "quarter"),
    ("fallback-back", "prev"), ("resume", "play"), ("switch-running", "lift"),
    ("move", "next"), ("reload-stale", "next"), ("fresh-step", "next"), ("finish", ""),
]
CAPTURES = {"end-boundary": "lift-end", "forward": "scrubbed", "fallback-back": "settle"}
TARGETS = "lift settle play prev next home quarter mid late end scrub".split()


def f32(value):
    return struct.unpack("<f", struct.pack("<f", value))[0]


# Keep independent expected sample lists. The two authored end times do not
# fall on full grid intervals. Settle has no rate estimate with only two keys.
TIMES = ([0., f32(.05), f32(.1), .125], [f32(i / 30) for i in range(64)] + [2.125])


def clock_state(clock):
    need(set(clock) == {"generation", "index", "time", "playing", "ticking", "clipGuard", "sourceGuard"}
         and all(type(clock[k]) is int and clock[k] >= 0
                 for k in ("generation", "index", "clipGuard", "sourceGuard"))
         and clock["generation"] and clock["index"] <= 1
         and all(type(clock[k]) is bool for k in ("playing", "ticking"))
         and type(clock["time"]) in (int, float) and math.isfinite(clock["time"])
         and 0 <= clock["time"] <= TIMES[clock["index"]][-1], "Invalid animation clock")
    return dict(clock, time=f32(clock["time"]))


def check_input(row, step, tag):
    hits = row["sample"]["hits"]
    w, h = row["window"]
    need(set(hits) == set(TARGETS), f"Unmeasured control at {step}")
    for key, b in hits.items():
        need(vector(b, 4) and min(b[0:2]) >= 0 and min(b[2:]) >= 9
             and b[0]+b[2] <= w+.5 and b[1]+b[3] <= h+.5, f"Clipped {key} at {step}")
    need(len(set(map(tuple, hits.values()))) == len(hits), f"Repeated target at {step}")
    actions = row["actions"]
    intended = ([tag] if tag else []) + (["next"] if step == "switch-stale" else [])
    need([event["target"] for event in actions] == intended, f"Wrong input at {step}")
    for event in actions:
        x, y, width, height = hits[event["target"]]
        fractions = (.2, .6) if event["target"] == "scrub" else (.5, .5)
        if event["target"] == "scrub":
            crossing = event.get("crossing")
            need(isinstance(crossing, list) and len(crossing) == 2 and
                 all(vector(p, 2) and abs(p[0] - (x+.8*width)) < .001 for p in crossing)
                 and abs(crossing[0][1] - (y+height+3)) < .001 and crossing[0][1] < h
                 and abs(crossing[1][1] - (y+height*.5)) < .001, "Missing external drag")
        for key, fraction in zip(("from", "to"), fractions):
            p = event[key]
            need(vector(p, 2) and abs(p[0] - (x+width*fraction)) < .001
                 and abs(p[1] - (y+height*.5)) < .001, f"Pointer missed {tag} at {step}")


def expected_after(row, clock, step, tag):
    if step == "reload-stale":
        return dict(clock, generation=clock["generation"]+1, time=0., clipGuard=0, sourceGuard=1)
    if step == "switch-stale":
        return dict(clock, index=1, time=0., clipGuard=1)
    if tag == "lift":
        return dict(clock, index=0, time=0., playing=False, ticking=False)
    if tag == "play":
        return dict(clock, playing=True, ticking=False)
    samples = TIMES[clock["index"]]
    t = clock["time"]
    if tag == "prev":
        t = samples[max(0, bisect_left(samples, t) - 1)]
    elif tag == "next":
        t = samples[min(len(samples) - 1, bisect_right(samples, t))]
    elif tag == "quarter":
        t = samples[-1] / 4
    elif tag == "scrub":
        x, _, width, _ = row["sample"]["hits"]["scrub"]
        end = row["actions"][0]["to"][0]
        t = f32(f32(f32(f32(end)-f32(x))/f32(width))*samples[-1])
        need(abs(t - .075) < 1e-6, "Scrub did not land between samples")
    return dict(clock, time=t, playing=False, ticking=False)


def check_sample(sample, clock, step, pixels):
    index, t = clock["index"], clock["time"]
    times = TIMES[index]
    at = bisect_right(times, t)-1
    slot = f"Sample {at}/{len(times)-1}" if t == times[at] else f"Between {at}–{at+1}"
    rate = "30 fps fallback" if index else "20.00 fps"
    need(sample["name"] == ("Settle" if index else "Lift") and sample["duration"] == times[-1]
         and sample["fps"] == (None if index else 20.) and sample["size"] == [512, 400]
         and sample["label"] == f"{slot}  ·  Review grid {rate}", f"Clip or review label at {step}")
    y = 1.5 - t*.5 if index else .25 + t*8
    world = sample["world"]
    need(vector(world, 3) and world[0] == world[2] == 0 and abs(world[1]-y) < 2e-5,
         f"Wrong carriage transform at {step}")
    digest = sample["pixels"]
    need(re.fullmatch("[0-9a-f]{64}", digest) is not None, f"Missing pixels at {step}")
    need(pixels.setdefault((index, t), digest) == digest, f"Different renders at identical pose at {step}")


def verify(log):
    lines, rows = [], []
    need(not any(s in log for s in ("MAGS_INPUT_", "MAGS_OUTPUT ", "MAGS_RECEIPT ",
                                    "MAGS_CLIP_ABORT", "panicked at")), "Unrelated action or failed replay")
    for line in log.splitlines():
        if line.startswith("MAGS_CLIP "):
            rows.append(json.loads(line[len("MAGS_CLIP "):]))
            lines.append(rows[-1]["before"])
        elif line.startswith("MAGS_CLIP"):
            lines.append(line)
    expected = []
    for step, tag in STEPS:
        if step in CAPTURES:
            expected.append("MAGS_CLIP_CAPTURE " + CAPTURES[step])
        expected.append(step)
    need(lines == expected + ["MAGS_CLIP_DONE"] and len(rows) == len(STEPS),
         "Missing, reordered or repeated clip action or capture")
    previous, pixels = None, {}
    for row, (step, tag) in zip(rows, STEPS):
        need(row["before"] == step and row["sha"] == HASH and vector(row["window"], 2)
             and row["window"] == rows[0]["window"], f"Changed source or viewport at {step}")
        sample = row["sample"]
        clock = clock_state(sample["clock"])
        if previous is None:
            previous = dict(generation=clock["generation"], index=0, time=0., playing=False,
                            ticking=False, clipGuard=0, sourceGuard=0)
        if step in ("pause-by-step", "switch-running"):
            need(previous["playing"] and .04 <= clock["time"] < 1.9 and clock["time"] > previous["time"],
                 f"Playback failed to advance at {step}")
            previous = dict(previous, time=clock["time"], ticking=True)
        need(clock == previous, f"Paint did not retain the acknowledged state at {step}")
        check_input(row, step, tag)
        check_sample(sample, clock, step, pixels)
        previous = expected_after(row, clock, step, tag)
        need(clock_state(row["after"]) == previous, f"Wrong transport result at {step}")
    by_step = {r["before"]: r["sample"]["pixels"] for r in rows}
    key_frames = ["first", "second", "partial", "end-boundary", "forward", "play", "fallback-back"]
    need(len({by_step[k] for k in key_frames}) == len(key_frames), "Frozen carriage or stale clip image")
    # A running frame can be a subpixel away from its next sample. Compare
    # both to their fixed start, then check the held frame against its repaint.
    need(by_step["play"] != by_step["pause-by-step"] and by_step["play"] != by_step["held"]
         and by_step["switch-running"] != by_step["move"], "Playing or stepped image was stale")
    return rows


def digest(exe):
    with exe.open("rb") as stream:
        h = hashlib.sha256()
        for block in iter(lambda: stream.read(2**20), b""):
            h.update(block)
        return h.hexdigest()


def stamp(path):
    s = path.stat()
    return (s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns)


def log_text(path):
    need(path.resolve(strict=True) == path and path.is_file() and path.stat().st_size < 2**22,
         "Unexpected or oversized input log")
    return path.read_bytes().decode("utf-8", "replace")


def run(args):
    os.umask(0o077)
    out = args.out.absolute()
    binary, capture = (p.resolve(strict=True) for p in (args.binary, args.capture))
    need(out.resolve() == out and not os.path.lexists(out) and binary != capture
         and all(p.is_file() and os.access(p, os.X_OK) for p in (binary, capture)),
         "Use a fresh private directory and distinct desktop and capture executables")
    with binary.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        need(all(data.find(s) >= 0 for s in (b"MAGS_CHECK_CLIP_GRID", b"MAGS_CLIP_CAPTURE", b"MAGS_CLIP_DONE")),
             "Desktop missing the debug input driver")
    pins = [digest(binary), digest(capture)]
    blob = lift()
    need(len(blob) == 29696 and hashlib.sha256(blob).hexdigest() == HASH, "Changed lift geometry or timing")
    out.mkdir(mode=0o700)
    home, lab = out / "home", out / "Lab"
    home.mkdir()
    (lab / "Assets").mkdir(parents=True)
    for marker in (".mags-disposable", ".mags-clip-grid"):
        (lab / marker).touch(exist_ok=False)
    asset = lab / "Assets/Lift.glb"
    with asset.open("xb") as f:
        f.write(blob)
    original = stamp(asset)
    env = dict(PATH="/usr/bin:/bin:/usr/sbin:/sbin", LANG="en_US.UTF-8", HOME=str(home),
               XDG_CONFIG_HOME=str(home / "preferences"), GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
               MAGS_EDITOR="1", MAGS_EDITOR_LAB=str(lab), MAGS_CHECK_INPUT="outputs", MAGS_CHECK_DRAW="1",
               MAGS_CHECK_CLIP_GRID="1", MAGS_DISABLE_STREAM="1")
    log = out / "input.log"
    frames = {}
    requested = list(CAPTURES.values())
    with log.open("xb") as output, (out / "capture.log").open("xb") as screen, subprocess.Popen(
            [binary], cwd=out, env=env, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT) as app:
        try:
            deadline = time.monotonic() + 90
            while app.poll() is None:
                need(time.monotonic() < deadline, "Timed out waiting for animation input")
                names = re.findall(r"^MAGS_CLIP_CAPTURE ([a-z-]+)\n", log_text(log), re.MULTILINE)
                need(names == requested[:len(names)] and len(frames) <= len(names) <= len(frames)+1,
                     "Unexpected clip capture sequence")
                if len(names) > len(frames):
                    name = names[-1]
                    target = out / f"{name}.png"
                    need(not os.path.lexists(target) and app.poll() is None, "Old or orphaned capture")
                    subprocess.run([capture, str(app.pid), target], check=True, timeout=7, cwd=out,
                                   env={k: env[k] for k in ("PATH", "LANG", "HOME")}, stdin=subprocess.DEVNULL,
                                   stdout=screen, stderr=subprocess.STDOUT)
                    frames[name] = screenshot(target)
                    need(app.poll() is None and lab.resolve(strict=True) == lab, "Lab changed during capture")
                    (lab / f".captured-{name}").touch(exist_ok=False)
                time.sleep(.03)
        finally:
            if app.poll() is None:
                app.kill()
    need(app.returncode == 0 and list(frames) == requested
         and len({f["sha256"] for f in frames.values()}) == len(requested)
         and len({(f["width"], f["height"]) for f in frames.values()}) == 1, "Missing or repeated capture")
    rows = verify(log_text(log))
    need(asset.resolve(strict=True) == asset and asset.is_file() and stamp(asset) == original
         and asset.read_bytes() == blob and list((lab / "Assets").iterdir()) == [asset]
         and not any(os.path.lexists(lab / name) for name in (".git", "ProjectSettings", "Library/AgentBridge"))
         and [digest(binary), digest(capture)] == pins, "Asset, executable or isolated environment changed")
    with (out / "verified.json").open("x") as proof:
        json.dump(dict(scope="Native GPUI on a disconnected synthetic GLB, no Unity", sha256=HASH,
                       desktopSha256=pins[0], captureSha256=pins[1], observations=rows, frames=frames), proof, indent=2)
    print("PASS GPUI animation · 22 observations · 2 scrubs · 2 foreign drags refused · partial endpoint · pause and clip switch · 2 stale guards")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--capture", type=Path, required=True)
    run(parser.parse_args())
