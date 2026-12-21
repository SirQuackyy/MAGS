"""Offline checks of the GLB and native receipt verifier. No window or capture helper is launched."""
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import re
import struct
import unittest

import clip_grid as grid


def receipts():
    # Explicit wall-clock examples for paused/playing boundaries, independent
    # of the verifier's grid search and transition code.
    times = [0, 0, .05, .1, .125, .125, .1, .075, .1, .075, .05, 0,
             .208, 7/30, 7/30, .53125, .5, .734, 0, .05, 0, .05, .05]
    labels = ["0/3", "0/3", "1/3", "2/3", "3/3", "3/3", "2/3", "1–2", "2/3", "1–2",
              "1/3", "0/64", "6–7", "7/64", "7/64", "15–16", "15/64", "22–23",
              "0/3", "1/3", "0/3", "1/3"]
    hits = {k: [30+n*60, 100, 50, 20] for n, k in enumerate(grid.TARGETS)}
    hits["scrub"] = [30, 200, 500, 14]
    rows = []
    for i, (step, key) in enumerate(grid.STEPS):
        second = 11 <= i <= 17
        t = grid.f32(times[i])
        clock = dict(generation=2 if i < 20 else 3, index=int(second), time=t,
                     playing=i in (12, 17), ticking=i in (12, 17),
                     clipGuard=int(11 <= i <= 19), sourceGuard=int(i >= 20))
        speed = "30 fps fallback" if second else "20.00 fps"
        label = ("Sample " if "/" in labels[i] else "Between ") + labels[i]
        y = 1.5 - .5*t if second else .25 + 8*t
        sample = dict(name="Settle" if second else "Lift", clock=clock, world=[0, y, 0],
                      duration=2.125 if second else .125, fps=None if second else 20,
                      label=f"{label}  ·  Review grid {speed}", size=[512, 400],
                      pixels=hashlib.sha256(str(y).encode()).hexdigest(), hits=deepcopy(hits))
        actions = []
        for tag in ([key] if key else []) + (["next"] if i == 10 else []):
            x, y, w, h = hits[tag]
            a, b = (.2, .6) if tag == "scrub" else (.5, .5)
            actions.append({"target": tag, "from": [x+a*w, y+h/2], "to": [x+b*w, y+h/2]})
            if tag == "scrub":
                actions[-1]["crossing"] = [[x+.8*w, y+h+3], [x+.8*w, y+h/2]]
        after = dict(clock, time=grid.f32(times[i+1]), playing=False, ticking=False)
        if i in (11, 16):
            after.update(time=t, playing=True)
        if i == 10:
            after.update(index=1, clipGuard=1)
        if i == 17:
            after.update(index=0)
        if i == 19:
            after.update(generation=3, clipGuard=0, sourceGuard=1)
        rows.append(dict(sha=grid.HASH, before=step, sample=sample, actions=actions,
                         after=after, window=[1360, 820]))
    return rows


def trace(rows):
    lines = []
    for row in rows:
        step = row["before"]
        if step in grid.CAPTURES:
            lines.append("MAGS_CLIP_CAPTURE " + grid.CAPTURES[step])
        lines.append("MAGS_CLIP " + json.dumps(row))
    return "\n".join(lines + ["MAGS_CLIP_DONE"])


class ClipGrid(unittest.TestCase):
    def test_lift_glb_is_exact_hash_and_channels(self):
        data = grid.lift()
        self.assertEqual(len(data), 29696)
        self.assertEqual(hashlib.sha256(data).hexdigest(), grid.HASH)
        magic, version, size, length, kind = struct.unpack_from("<4sIII4s", data)
        self.assertEqual((magic, version, size, kind), (b"glTF", 2, len(data), b"JSON"))
        doc = json.loads(data[20:20+length])
        start = 28+length
        self.assertEqual(doc["nodes"][1]["name"], "Carriage")
        self.assertEqual([a["name"] for a in doc["animations"]], ["Lift", "Settle"])
        for animation, times, heights in zip(doc["animations"], [[0, .05, .1, .125], [0, 2.125]],
                                            [[.25, .65, 1.05, 1.25], [1.5, .4375]]):
            self.assertEqual(animation["channels"], [{"sampler": 0, "target": {"node": 1, "path": "translation"}}])
            sampler = animation["samplers"][0]
            self.assertEqual(sampler["interpolation"], "LINEAR")
            for key, expected in (("input", times), ("output", [k for y in heights for k in (0, y, 0)])):
                entry = doc["accessors"][sampler[key]]
                view = doc["bufferViews"][entry["bufferView"]]
                values = struct.unpack_from("<"+"f"*len(expected), data, start+view["byteOffset"])
                self.assertEqual(list(values), list(map(grid.f32, expected)))

    def test_native_driver_and_python_protocol_agree(self):
        driver = Path(__file__).resolve().parents[2] / "crates/gamedev-studio/src/app/editor/outputs/clip_grid_input.rs"
        source = driver.read_text()
        self.assertIn(grid.HASH, source)
        steps = source.split("let steps = [", 1)[1].split("];", 1)[0]
        self.assertEqual(re.findall(r'\("([^"]+)", "([^"]*)", "([^"]*)"\)', steps),
                         [(step, tag, grid.CAPTURES.get(step, "")) for step, tag in grid.STEPS])

    def test_success(self):
        rows = receipts()
        self.assertEqual(grid.verify(trace(rows)), rows)
        self.assertEqual(sum(len(r["actions"]) for r in rows), 21)

    def test_refuses_wrong_final_interval_or_pose_and_paused_drift(self):
        for i, key, value in [(3, "time", .1), (4, "time", 0.), (7, "time", .125),
                              (9, "time", 0.), (12, "playing", True), (12, "ticking", True),
                              (13, "time", .27), (15, "time", 14/30), (17, "playing", True)]:
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                rows = receipts()
                rows[i]["after"][key] = value
                grid.verify(trace(rows))
        for i, key, value in [(7, "world", [0, .65, 0]), (4, "duration", .15),
                              (3, "world", [0, float("nan"), 0]), (12, "fps", 30),
                              (15, "label", "Sample 16/64  ·  Review grid 30 fps fallback"),
                              (13, "pixels", "0"*64), (21, "name", "Settle")]:
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                rows = receipts()
                rows[i]["sample"][key] = value
                grid.verify(trace(rows))
        rows = receipts()
        rows[4]["sample"]["pixels"] = rows[3]["sample"]["pixels"]
        with self.assertRaises(ValueError):
            grid.verify(trace(rows))

    def test_rejects_wrong_clip_or_generation_and_unexercised_stale_guard(self):
        for i, key, value in [(10, "clipGuard", 0), (10, "index", 0), (10, "time", .05),
                              (19, "generation", 2), (19, "sourceGuard", 0), (19, "time", .05)]:
            with self.subTest(i=i, key=key), self.assertRaises(ValueError):
                rows = receipts()
                rows[i]["after"][key] = value
                grid.verify(trace(rows))
        rows = receipts()
        rows[6]["sha"] = "b"*64
        with self.assertRaises(ValueError):
            grid.verify(trace(rows))

    def test_rejects_missed_controls_disconnected_captures_and_duplicates(self):
        original = trace(receipts())
        for bad in (original.replace("MAGS_CLIP_CAPTURE settle\n", ""),
                    original.replace("MAGS_CLIP_CAPTURE lift-end", "MAGS_CLIP_CAPTURE scrubbed"),
                    original+"\nMAGS_CLIP_ABORT failure", original+"\nMAGS_CLIP_DONE",
                    original.replace("MAGS_CLIP_DONE", "MAGS_INPUT_DONE")):
            with self.assertRaises(ValueError):
                grid.verify(bad)
        for mutate in (lambda r: r[6]["actions"][0]["to"].__setitem__(0, 130),
                       lambda r: r[6]["actions"][0].pop("crossing"),
                       lambda r: r[6]["actions"][0]["crossing"][0].__setitem__(1, 207),
                       lambda r: r[7]["sample"]["hits"]["next"].__setitem__(1, 820),
                       lambda r: r[10]["actions"].pop(),
                       lambda r: r[11]["sample"]["clock"].update(playing=0),
                       lambda r: r[17]["sample"]["clock"].update(time=.5)):
            with self.assertRaises(ValueError):
                rows = receipts()
                mutate(rows)
                grid.verify(trace(rows))


if __name__ == "__main__":
    unittest.main()
