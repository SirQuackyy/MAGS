"""Synthetic log tests only. These do not run Unity or the Studio."""
import json
import unittest

from check_increment_snap import check
from test_check_snap_guards import sample


def trace():
    lines = []
    for line in sample():
        if line.startswith("MAGS_SNAP_START "):
            step = json.loads(line.split(" ", 1)[1])["step"]
            on = step in ("v", "ctrl-shift")
            lines.append("MAGS_INCREMENT_CLICK " + json.dumps(dict(step=step, on=on, revision=7,
                                                                  move=[0.25, 0.5, 1.])))
        if line.startswith("MAGS_SNAP_TOKEN "):
            lines.append("MAGS_INCREMENT_GRIP " + json.dumps(dict(step=step, axis=0,
                                                                 increment=0.25 if on else None)))
        lines.append(line)
    return lines


class IncrementReplay(unittest.TestCase):
    def test_all_real_guards_are_required(self):
        lines = trace()
        verdict = check("\n".join(lines))
        self.assertEqual(verdict["captured"], [0.25, None, 0.25, None])
        self.assertEqual(verdict["commits"], 0)
        for i, line in enumerate(lines):
            for other in ([], [line, line]):
                with self.subTest(index=i, copies=len(other)), self.assertRaises(ValueError):
                    check("\n".join(lines[:i]+other+lines[i+1:]))

    def test_stuck_toggle_wrong_owner_wrong_axis_and_extra_writes(self):
        text = "\n".join(trace())
        for old, new in [
            ('"on": true', '"on": false'), ('"on": false', '"on": 0'),
            ('"move": [0.25, 0.5, 1.0]', '"move": [0.25, 99, 1.0]'),
            ('"revision": 7', '"revision": 8'), ('"axis": 0', '"axis": 1'),
            ('"increment": 0.25', '"increment": null'), ('"increment": null', '"increment": 0.25'),
            ('"increment": 0.25', '"increment": true'),
            ('"increment": 0.25', '"increment": 0.5'),
            ('MAGS_SNAP_DONE guard-only', 'MAGS_SNAP_DONE guard-only\nMAGS_RECEIPT "commit" ok=true ms=2'),
        ]:
            with self.subTest(change=new), self.assertRaises(ValueError):
                self.assertIn(old, text)
                check(text.replace(old, new, 1))
        with self.assertRaises(ValueError):
            check("\n".join(sample()))


if __name__ == "__main__":
    unittest.main()
