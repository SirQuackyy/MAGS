"""Test the alignment receipt checker only. No running desktop or Editor."""
import json
import tempfile
from pathlib import Path
import unittest

import story_align as align


def trace():
    rows = []
    for i, (step, action, state, undo, redo) in enumerate(align.STEPS):
        voice = 2.984 if i in (5, 6, 8) else 2.517
        motion = 3.5 if i == 20 else 3.3
        length = .853 if i in (15, 16, 18, 19, 20) else 1.3
        d = None
        if state != "-":
            at, cap, point, earlier, later, key = align.VALUES[state]
            label = "5 camera keys in shot" if not key else (
                f"Camera key {key}/5 · Subject XYZ {key}.00, {key+1}.00, {key+2}.00")
            d = dict(undo=undo, redo=redo, dirty=i in (5, 6, 8, 15, 16, 18, 19, 20),
                     keys=step not in ("show-voice", "length", "show-motion"),
                     length=13 <= i <= 18, times=[at, cap], at=point,
                     previous=earlier, next=later, guide=f"Timeline {point:.3f} s · {label}")
        rows.append(dict(before=step, action=action, scene=True, shot=int(i>0), viewport=[1260,810],
                         windowActive=True, keys=align.KEYS, draft=d, light=2.517, voice=voice, line=voice,
                         motion=motion, duration=length, selected=None if i==0 else "Audio" if i<=10 else "Animation",
                         position=0 if i==0 else voice if i<=10 else motion,
                         xy=[210,580] if type(action) is int or action in ("Audio", "Animation") else None))
    return rows


class Alignment(unittest.TestCase):
    def test_success_and_exact_receipt_order(self):
        rows = trace()
        with tempfile.TemporaryDirectory() as d:
            path=Path(d)/"input.log"
            lines="".join(f"{align.PREFIX} {json.dumps(row)}\n" for row in rows)
            path.write_text(lines+align.PREFIX+"_DONE\n")
            align.verify(align.parse(path))
            for suffix in ("", "_ABORT", "_DONE\n"+align.PREFIX+"_DONE"):
                path.write_text(lines+align.PREFIX+suffix+"\n")
                with self.assertRaises(ValueError):
                    align.parse(path)
        with self.assertRaises(ValueError):
            align.verify(rows[:-1])

    def test_rejects_disabled_input_drift_stale_poses_or_lost_scene(self):
        for i, field, value in [(4,"voice",2.0), (5,"line",2.517), (6,"light",2.984),
                                (9,"selected","Signals"), (14,"windowActive",False),
                                (15,"motion",3.5), (15,"duration",1.3), (16,"keys",[]),
                                (19,"xy",[210,800]), (20,"position",3.3), (21,"scene",False)]:
            with self.subTest(i=i, field=field), self.assertRaises(ValueError):
                rows=trace()
                rows[i][field]=value
                align.verify(rows)

    def test_rejects_missing_undo_wrong_limit_and_uncancelled_draft(self):
        for i, field, value in [(4,"previous",2.), (5,"undo",2), (7,"redo",0), (9,"dirty",True),
                                (13,"length",False), (15,"at",3.3), (17,"guide","wrong pose"),
                                (19,"next",4.153), (20,"times",[.9,.853])]:
            with self.subTest(i=i, field=field), self.assertRaises(ValueError):
                rows=trace()
                rows[i]["draft"][field]=value
                align.verify(rows)
        rows = trace()
        rows[-1]["draft"] = rows[-2]["draft"]
        with self.assertRaises(ValueError):
            align.verify(rows)


if __name__ == "__main__":
    unittest.main()
