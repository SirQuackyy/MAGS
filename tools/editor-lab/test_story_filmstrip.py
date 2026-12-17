"""Synthetic receipts only, no application or live camera."""
import json
import math
import tempfile
import unittest
from pathlib import Path

import story_filmstrip as film


def trace():
    rows = []
    measured = {"start": 650, "near-end": 4320, "wrapped": 5580, "pause": 6320}
    for i, (name, action, shot, at) in enumerate(film.STEPS):
        elapsed = measured.get(name)
        if at is None:
            at = math.floor((2.417 + ((elapsed or measured["pause"]) % 5000)/1000) * 30) / 30
        rows.append(dict(before=name, action=action, scene=True, shot=shot, frame=math.floor(at*30+1e-8), time=at,
                         viewport=[1260, 810], xy=[80*(action-20), 461] if type(action) is int else None,
                         strip=0 < i < 15, windowActive=True, mix=False, draft=False, boards=[True, True, False],
                         lane="Camera" if i in (2,3,5,12,13,14,15) else None,
                         repeat=elapsed is not None, elapsedMs=elapsed))
    return rows


class Filmstrip(unittest.TestCase):
    def test_trace_order_and_completion(self):
        rows = trace()
        with tempfile.TemporaryDirectory() as d:
            path = Path(d)/"trial.log"
            events = "".join(f"{film.PREFIX} {json.dumps(r)}\n" for r in rows)
            path.write_text(events+film.PREFIX+"_DONE\n")
            film.verify(film.parse(path))
            for suffix in ("_ABORT trial", "", "_DONE\n"+film.PREFIX+"_DONE"):
                path.write_text(events+film.PREFIX+suffix+"\n")
                with self.assertRaises(ValueError):
                    film.parse(path)
        with self.assertRaises(ValueError):
            film.verify(rows[:-1])

    def test_rejects_failed_navigation_and_wrong_or_missing_board(self):
        for i, field, value in [(0,"scene",False),(1,"xy",None),(1,"xy",[399,461]),(2,"time",2.4),(3,"action","left"),
                                (4,"time",2.417),(5,"lane","Dialogue"),(9,"windowActive",False),
                                (12,"boards",[True]*3),(13,"shot",1),(14,"draft",True),(15,"strip",True)]:
            with self.subTest(i=i, field=field), self.assertRaises(ValueError):
                rows = trace()
                rows[i][field] = value
                film.verify(rows)

    def test_rejects_stall_early_wrap_and_non_pausing(self):
        for i, field, value in [(6,"repeat",False),(7,"elapsedMs",4010),(8,"time",7.416),
                                (9,"mix",True),(10,"elapsedMs",6440),(11,"repeat",True)]:
            with self.subTest(i=i, field=field), self.assertRaises(ValueError):
                rows = trace()
                rows[i][field] = value
                film.verify(rows)
        for i, frame in [(6,72), (7,85), (8,223), (9,85), (10,114), (11,115)]:
            with self.subTest(i=i, frame=frame), self.assertRaises(ValueError):
                rows = trace()
                rows[i].update(frame=frame, time=frame/30)
                film.verify(rows)


if __name__ == "__main__":
    unittest.main()
