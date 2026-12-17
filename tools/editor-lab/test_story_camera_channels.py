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


def key_trace(steps=replay.KEY_STEPS):
    # Independent values for the Y changes at #2 and #3. The old Y at the
    # last key stays visible whenever only the middle key is used.
    def captured(first=5, middle=1.5, end_y=4, end_z=12):
        keys = camera(first, middle, -2, end_z)
        keys[2]["offset"][1] = end_y
        return keys

    rows = []
    for step, mask, selected, replaced, omitted in steps:
        row = dict(before=step, scene=True, shot="approach", replaced=replaced, plan=camera(0, 1.2, 6, 5),
                   draft=None if step in ("open", "finish") else camera(0, 1.2, 6, 5),
                   notice=replay.CHANGED if step in ("blocked", "back") else None,
                   reply={"seed": captured(), "mismatch": captured(end_y=6)}.get(step), preview=None)
        if mask:
            all_keys = not omitted
            retain_end = 2 in omitted
            middle = 1.2 if mask == "XYZ" else 1.5
            values = captured(5 if all_keys else 0, middle, 2 if retain_end else 4, 5 if retain_end else 12)
            if step == "omit-curve":
                sample = [5, 2, 10]
            elif middle == 1.5:
                sample = [3.8 if all_keys else .8, .4, 8.8]
            else:
                sample = [3.5 if all_keys else 1, 0, 8.5]
            row["preview"] = dict(keys=values, clip=[dict(v) for v in values], raw=captured(),
                                  curve="hold" if step == "omit-curve" else "linear", partial=step != "omit-curve",
                                  changes=[0, 1, 2], at=selected, selected=selected,
                                  cursor=[0, middle, 2.4][selected], sample=sample)
        rows.append(row)
    return rows


class IndividualKeys(unittest.TestCase):
    def test_independent_key_filter_and_old_replay_remain_distinct(self):
        self.assertEqual(len(key_trace()), 21)
        replay.verify(key_trace(), True)
        for rows, key_filter in [(key_trace(), False), (trace(), True), (key_trace()[:-1], True)]:
            with self.assertRaises(ValueError):
                replay.verify(rows, key_filter)

    def test_reject_wrong_visible_selection_stale_reply_or_implicit_edit(self):
        for step, path, value in [
            ("obsolete-key", ("preview", "keys", 0, "offset", 0), 5),
            ("next-key", ("replaced",), True),
            ("omit-time", ("replaced",), True),
            ("last-key", ("preview", "sample", 1), 6),
            ("key-preview", ("preview", "keys", 2, "offset", 1), 4),
            ("key-preview", ("preview", "keys", 1, "offset", 1), 6),
            ("key-preview", ("preview", "clip", 1, "t"), 1.5),
            ("key-preview", ("preview", "changes"), [1]),
            ("include-again", ("preview", "at"), 0),
            ("all-keys", ("preview", "keys", 2, "offset", 1), 2),
            ("all-keys-disabled", ("preview", "keys", 0, "offset", 0), 0),
            ("prev-key", ("replaced",), True),
            ("mismatch", ("reply", 2, "offset", 1), 4),
            ("blocked", ("notice",), None),
            ("back", ("replaced",), True),
            ("discard", ("draft", 1, "offset", 1), -2),
            ("finish", ("plan", 2, "offset", 2), 12),
        ]:
            with self.subTest(step=step):
                rows = key_trace()
                target = next(row for row in rows if row["before"] == step)
                for part in path[:-1]:
                    target = target[part]
                target[path[-1]] = value
                with self.assertRaises(ValueError):
                    replay.verify(rows, True)


def graph_trace():
    rows = key_trace(replay.GRAPH_STEPS)
    # 480 usable points across a 2.4 s shot. Input should land on both sides
    # of the excluded first and last keys and the three distinct central points.
    points = {
        "unity-end": (486, 99), "script-middle": (246, 63), "skipped-end": (486, 99),
        "unity-middle": (306, 85), "miss": (126, 74), "script-first": (6, 49),
        "draft-middle": (246, 85), "next": (6, 27), "blocked": (486, 99),
    }
    for row in rows:
        if row["before"] in points:
            x, y = points[row["before"]]
            row["plot"] = dict(width=492, height=128, x=x, y=y)
    return rows


class GraphReview(unittest.TestCase):
    def test_nine_graph_inputs_cover_full_and_partial_selection(self):
        rows = graph_trace()
        self.assertEqual(len(rows), 20)
        self.assertEqual(sum("plot" in r for r in rows), 9)
        replay.verify(rows, graph=True)
        for wrong in [rows[:-1], key_trace(), trace()]:
            with self.assertRaises(ValueError):
                replay.verify(wrong, graph=True)

    def test_reject_wrong_marker_coords_clock_or_stale_edit(self):
        for step, path, wrong in [
            ("script-middle", ("plot", "x"), 306),
            ("unity-middle", ("plot", "y"), 63),
            ("draft-middle", ("plot", "x"), 306),
            ("miss", ("plot", "width"), float("nan")),
            ("only-middle", ("preview", "selected"), 2),
            ("script-first", ("replaced",), True),
            ("graph-preview", ("preview", "cursor"), 1.5),
            ("graph-preview", ("preview", "raw", 1, "t"), 1.2),
            ("graph-preview", ("preview", "clip", 1, "offset", 1), 6.),
            ("blocked", ("notice",), None),
            ("back", ("preview", "selected"), 2),
            ("finish", ("plan", 1, "t"), 1.5),
        ]:
            with self.subTest(step=step):
                rows = graph_trace()
                field = next(row for row in rows if row["before"] == step)
                for part in path[:-1]:
                    field = field[part]
                field[path[-1]] = wrong
                with self.assertRaises(ValueError):
                    replay.verify(rows, graph=True)


if __name__ == "__main__":
    unittest.main()
