import copy
import json
import unittest
from playtest_reload import PREFIX, STAGES, digest, verify_reload


def samples():
    frames = [
        dict(stream=7, seq=71, age=35, sha256=digest(True)),
        dict(stream=7, seq=105, age=53, sha256=digest(False)),
    ]
    missing = [dict(unavailable="No Game stream"), dict(unavailable="No camera stream")]
    rows = []
    for stage, action, event, enlarged, back in STAGES:
        lost = stage in ("lost", "still-lost")
        source = dict(id=event, connection=1, current=2, label="Recorded · prior connection",
                      at=13301 if lost else 13300, packets=copy.deepcopy(missing if lost else frames))
        rows.append(dict(stage=stage, action=action, reloaded=back, selected=source,
                         enlarged=enlarged, related=None if lost else 5, events=6,
                         widths=[340.0, None] if enlarged == 0 else [165.0, 165.0],
                         connected=False, game=False, camera=False))
    return rows


def trace(rows):
    return "\n".join([PREFIX + json.dumps(r) for r in rows] + ["MAGS_QA_DONE"])


class Replay(unittest.TestCase):
    def test_pair_and_distinct_sides(self):
        self.assertNotEqual(digest(True), digest(False))
        self.assertEqual(verify_reload(trace(samples())), samples())

    def test_misattribution_and_unpainted_or_live_rejected(self):
        for index, update in [(1, {"related": 6}), (2, {"widths": [160, None]}),
                              (3, {"connected": True}), (3, {"camera": True}), (3, {"game": True}),
                              (3, {"reloaded": False}), (4, {"events": 7}), (4, {"related": 5}),
                              (5, {"widths": [None, 160]}), (5, {"enlarged": False})]:
            with self.subTest(stage=index, update=update), self.assertRaises(ValueError):
                rows = samples()
                rows[index].update(update)
                verify_reload(trace(rows))

    def test_exact_identity_and_content(self):
        for key, value in [("at", 13301), ("connection", 2), ("current", 1), ("id", 4),
                           ("label", "Game · final frame"), ("packets", [])]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                rows = samples()
                rows[3]["selected"][key] = value
                verify_reload(trace(rows))
        for key, value in [("seq", 72), ("stream", 9), ("age", 34), ("sha256", digest(False))]:
            with self.subTest(key=key), self.assertRaises(ValueError):
                rows = samples()
                rows[5]["selected"]["packets"][0][key] = value
                verify_reload(trace(rows))

    def test_backfill_duplicate_and_order(self):
        rows = samples()
        rows[4]["selected"]["packets"] = rows[2]["selected"]["packets"]
        for changed in [rows, rows[:-1], rows + [rows[-1]], rows[::-1]]:
            with self.assertRaises(ValueError):
                verify_reload(trace(changed))
