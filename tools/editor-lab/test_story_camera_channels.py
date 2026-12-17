"""Offline checks of the channel receipt verifier. No application or Editor."""
import json
from pathlib import Path
import tempfile
import tomllib
import unittest

import story_camera_channels as replay


def camera(x, middle, y, z):
    return [dict(t=0., offset=[x, 2., 10.]), dict(t=middle, offset=[2., y, 7.]),
            dict(t=2.4, offset=[4., 2., z])]


def trace():
    # Independent states for the authored fixture. Each tuple is X at key 0,
    # middle key time and Y, final Z, curve, changed rows and the 600 ms pose.
    options = {
        "XYZTC": (5, 1.5, -2, 12, "hold", [0, 1, 2], [5, 2, 10]),
        "YZTC": (0, 1.5, -2, 12, "hold", [1, 2], [0, 2, 10]),
        "ZTC": (0, 1.5, 6, 12, "hold", [1, 2], [0, 2, 10]),
        "TC": (0, 1.5, 6, 5, "hold", [1], [0, 2, 10]),
        "C": (0, 1.2, 6, 5, "hold", [], [0, 2, 10]),
        "XYZT": (5, 1.5, -2, 12, "linear", [0, 1, 2], [3.8, .4, 8.8]),
        "XYZ": (5, 1.2, -2, 12, "linear", [0, 1, 2], [3.5, 0, 8.5]),
        "YZ": (0, 1.2, -2, 12, "linear", [1, 2], [1, 0, 8.5]),
    }
    rows = []
    for step, mask, selected, replaced in replay.STEPS:
        raw = camera(5, 1.5, -2, 12)
        row = dict(before=step, scene=True, shot="approach", plan=camera(0, 1.2, 6, 5), replaced=replaced,
                   notice=replay.CHANGED if step in ("blocked", "back") else None,
                   draft=None if step in ("open", "finish") else camera(0, 1.2, 6, 5),
                   reply={"seed": raw, "mismatch": camera(9, 1.5, -2, 12)}.get(step), preview=None)
        if mask:
            x, middle, y, z, curve, changes, sample = options[mask]
            row["preview"] = dict(keys=camera(x, middle, y, z), clip=camera(x, middle, y, z), raw=raw,
                                  curve=curve, partial=mask != "XYZTC", changes=changes,
                                  at=int(selected == 2), selected=selected, cursor=[0, middle, 2.4][selected],
                                  sample=sample)
        rows.append(row)
    return rows


class CameraChannels(unittest.TestCase):
    def test_seed_and_twenty_receipts(self):
        script = (Path(__file__).parent/"storyboard/pier-lights.toml").read_text()
        shot = tomllib.loads(script.replace('id = "approach"', replay.SEED))["shot"][0]
        self.assertEqual(shot["camera_keys"], camera(0, 1.2, 6, 5))
        self.assertEqual(shot["camera_interpolation"], "linear")
        self.assertEqual(len(trace()), 20)
        replay.verify(trace())

    def test_reject_wrong_channels_or_clock(self):
        for step, path, value in [
            ("partial-preview", ("preview", "keys", 0, "offset", 0), 5),
            ("partial-preview", ("preview", "clip", 1, "t"), 1.5),
            ("keep-script-time", ("preview", "sample", 0), 3.5),
            ("keep-script-x", ("preview", "curve"), "hold"),
            ("all", ("preview", "changes"), [0]),
            ("all-disabled", ("preview", "partial"), True),
            ("mismatch", ("preview", "selected"), 1),
            ("blocked", ("preview", "cursor"), float("nan")),
        ]:
            with self.subTest(step=step):
                self.reject(step, path, value)

    def test_reject_stale_or_accepted(self):
        for step, path, value in [
            ("obsolete", ("replaced",), False),
            ("omit-y", ("replaced",), True),
            ("all", ("replaced",), True),
            ("keep-script-curve", ("replaced",), True),
            ("mismatch", ("reply", 0, "offset", 0), 5),
            ("blocked", ("notice",), None),
            ("blocked", ("preview", "raw", 0, "offset", 0), 0),
            ("back", ("replaced",), True),
            ("discard", ("draft", 1, "offset", 1), -2),
            ("finish", ("plan", 2, "offset", 2), 12),
        ]:
            with self.subTest(step=step):
                self.reject(step, path, value)

    def reject(self, step, path, value):
        rows = trace()
        field = next(row for row in rows if row["before"] == step)
        for part in path[:-1]:
            field = field[part]
        field[path[-1]] = value
        with self.assertRaises(ValueError):
            replay.verify(rows)

    def test_no_early_exit_or_foreign_receipt(self):
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder)/"input.log"
            body = "".join(f"{replay.PREFIX} {json.dumps(row)}\n" for row in trace())
            done = replay.PREFIX + "_DONE\n"
            log.write_text(body + done)
            replay.verify(replay.parse(log))
            for bad in (body, body + done + done, body + replay.PREFIX + "_ABORT\n" + done,
                        body.split("\n", 1)[1] + done, body.replace('"open"', '"seed"') + done):
                log.write_text(bad)
                with self.assertRaises(ValueError):
                    replay.verify(replay.parse(log))


if __name__ == "__main__":
    unittest.main()
