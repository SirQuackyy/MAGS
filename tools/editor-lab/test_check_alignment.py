import json
import unittest
from check_alignment import check


def sample():
    lines = ['MAGS_RECEIPT "select" ok=true ms=40']
    for i, step in enumerate("ctrl-1 ctrl-3 inspector ctrl-1 held ime align undo finish".split()):
        if i == 7:
            lines += ['MAGS_RECEIPT "alignToView" ok=true ms=38',
                      'MAGS_ALIGN_CONFIRMED {"sequence":14,"revision":9,"age":43}']
        if i == 8:
            lines += ['MAGS_RECEIPT "undo" ok=true ms=23', 'MAGS_RECEIPT "snapshot" ok=true ms=12']
        row = dict(step=step, stream=0, sequence=i+10, revision=6 if i < 7 else 9 if i == 7 else 11,
                   panel="Inspector" if i in (2, 3) else "Scene", dirty=i == 7,
                   scale=[1.25, 1, 0.85], chord="ctrl-shift-f",
                   position=[4, 3, -7] if i == 7 else [0, 0, 0],
                   rotation=[12.60438, 333.43495, 0] if i == 7 else [0, 0, 0])
        lines.append("MAGS_ALIGN " + json.dumps(row))
    return "\n".join(lines)


class AlignmentEvidenceTests(unittest.TestCase):
    def test_confirmed_bindings(self):
        text = sample()
        for chord in ("ctrl-shift-f", "cmd-shift-f"):
            result = check(text.replace("ctrl-shift-f", chord))
            self.assertEqual(result["binding"], chord)
            self.assertTrue(result["restoredPose"])

    def test_unconfirmed_pose_rejected(self):
        text = sample()
        for before, after in [
            ('"age":43', '"age":251'), ('"sequence":14', '"sequence":32'),
            ('"revision":9', '"revision":7'), ("333.43495", "300"), ('4, 3, -7', '4, 3, -6'),
            ('"Inspector"', '"Scene"'), ('"dirty": true', '"dirty": false'),
            ('"revision": 11', '"revision": 9'), ('"stream": 0', '"stream": 1'),
            ('"scale": [1.25', '"scale": [1.0')
        ]:
            self.assertIn(before, text)
            with self.subTest(before=before), self.assertRaises(ValueError):
                check(text.replace(before, after, 1))

    def test_no_unverified_undo_or_write_replay(self):
        text = sample()
        for line in text.splitlines():
            if line.startswith(("MAGS_RECEIPT ", "MAGS_ALIGN_CONFIRMED ")):
                for replacement in ["", line+"\n"+line]:
                    with self.subTest(line=line), self.assertRaises(ValueError):
                        check(text.replace(line, replacement))
        with self.assertRaises(ValueError):
            check(text+'\nMAGS_RECEIPT "save" ok=true ms=2')
