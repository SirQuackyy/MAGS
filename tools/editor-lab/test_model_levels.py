"""Read-only replay checks. No desktop, service or Unity is required."""
import json
import unittest

import model_levels as levels
from model_uv import vector


def receipt(bad=False):
    lines = []
    for step, level, faces, name in (("orbit", None, 236, ""), ("first", None, 236, ""),
                                     ("second", 0, 224, "fine"), ("all", 1, 12, "coarse"),
                                     ("finish", None, 236, "all")):
        if name:
            lines.append("MAGS_UV_CAPTURE " + name)
        orbit = [0, 0, 1] if step == "orbit" or (bad and name == "coarse") else [42, 2, 1]
        sample = dict(mode="model", level=level, visibleFaces=faces, orbit=orbit)
        lines.append("MAGS_UV " + json.dumps(dict(before=step, sameLoad=True, sha=levels.HASH, sample=sample)))
    return "\n".join(lines + ["MAGS_UV_DONE"])


class Detail(unittest.TestCase):
    def test_exact_camera_and_level_sequence(self):
        self.assertEqual(len(levels.verify(receipt(), vector)), 5)

    def test_drift_or_repetition_never_succeeds(self):
        good = receipt()
        for changed in (receipt(True), good.replace(levels.HASH, "0"*64, 1),
                        good.replace("224", "12"), good.replace("CAPTURE fine", "CAPTURE all"),
                        good.replace('"level": 1', '"level": 0'), good.replace("true", "false", 1)):
            self.assertNotEqual(changed, good)
            with self.assertRaises(ValueError):
                levels.verify(changed, vector)
        with self.assertRaises(ValueError):
            levels.derivative(b"unexpected")
