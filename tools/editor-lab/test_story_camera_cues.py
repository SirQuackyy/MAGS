"""Synthetic camera cue receipts only. Never launch the app or initialize a real project."""
from pathlib import Path
import json
from tempfile import TemporaryDirectory
import unittest

import story_camera_cues as lab


def fixture():
    def keys(*times):
        return [dict(t=t, offset=[0, 1.6, 1.4]) for t in times]

    order = ("voice open signal tick-dialogue prev-disabled tick-voice frame-grid previous "
             "animation trigger trigger-preview insert occupied dialogue missing-audio "
             "next-disabled back move undo redo discard finish").split()
    markers = [
        [0, "Dialogue", "Line.beacon_lit", 2.517], [1, "Audio", "beacon_lit", 2.517],
        [2, "Signals", "Light", 2.517], [3, "Animation", "Lamp", 3.3],
        [4, "Signals", "Trigger · Dim · Lamp", 4.8], [5, "Dialogue", "Line.second_bell", 5.4],
        [6, "Audio", "second_bell", 5.4],
    ]
    selected = [None, None, 1, 2, 0, 0, 1, None, 2, 3, 4, 4, 4, 4, 5, 6, 6, 5, 5, 5, 5, None]
    rows = []
    for i, (step, m) in enumerate(zip(order, selected)):
        active = 2 <= i <= 20
        dirty = 12 <= i <= 20
        moved = step in ("undo", "discard")
        local = (markers[m][3] - 2.4 if m is not None else 4/30) if active else None
        rows.append(dict(before=step, scene=True, waveforms=1, playing=False, busy=False, palette=False, stale=False,
                         notice=None, shot=0 if not i else 1, active=active,
                         cue=markers[m] if m is not None else None, count=7 if active else None,
                         source=["Audio", 2.517] if i else None, cursor=local,
                         selected=int(dirty) if active else None, dirty=dirty if active else None,
                         undo=(2 if moved else int(dirty)) if active else None,
                         redo=int(step == "redo") if active else None,
                         keys=(keys(0, 3.0 if moved else 2.4, 5) if dirty else keys(0, 5)) if active else None,
                         planKeys=keys(0, .4, 3.4 if moved else 2.8, 5.4) if dirty else keys(0, 5.4)))
    return rows


class CameraCueTests(unittest.TestCase):
    def test_complete_no_save_trajectory(self):
        lab.verify(fixture())

    def test_abort_duplicate_reordered_missing_or_trailing_input(self):
        rows = fixture()
        with TemporaryDirectory() as tmp:
            log = Path(tmp) / "input.log"
            text = "".join("MAGS_CAMERA_CUES " + json.dumps(r) + "\n" for r in rows)
            done = "MAGS_CAMERA_CUES_DONE\n"
            log.write_text(text + done)
            lab.verify(lab.parse(log))
            for suffix in ("", "MAGS_CAMERA_CUES_ABORT undo\n"+done, done+done, done+text):
                log.write_text(text + suffix)
                with self.assertRaises(ValueError):
                    lab.parse(log)
        for trace in (rows[:-1], rows[:3]+rows[2:], rows[:3]+rows[4:5]+rows[3:4]+rows[5:]):
            with self.assertRaises(ValueError):
                lab.verify(trace)

    def test_reject_wrong_event_identity_stale_focus_and_navigation(self):
        for i, key, value in (
            (0,"scene",False), (0,"waveforms",0), (1,"source",["Audio",2.5]), (2,"cue",[0,"Dialogue","Line.beacon_lit",2.517]),
            (3,"cue",[2,"Signals","Trigger · Dim · Lamp",2.517]), (4,"undo",1), (5,"selected",1),
            (6,"cursor",.133), (7,"cursor",.117), (8,"count",True), (9,"active",0),
            (10,"cue",[4,"Signals","Trigger · Dim · Another lamp",4.8]), (10,"playing",True),
            (10,"busy",True), (11,"cursor",2.8), (12,"stale",True), (13,"undo",2),
            (14,"palette",True), (15,"cue",[6,"Audio","beacon_lit",5.4]),
            (16,"undo",2), (17,"selected",0), (18,"cursor",float("nan")),
            (19,"redo",0), (20,"dirty",False), (21,"notice","Saved"), (21,"keys",[]),
        ):
            with self.subTest(step=i,key=key), self.assertRaises(ValueError):
                rows = fixture()
                rows[i][key] = value
                lab.verify(rows)

    def test_shot_clock_blend_hold_move_and_discard(self):
        for i, source, index, field, bad in (
            (11,"planKeys",1,"t",5.), (12,"planKeys",1,"t",0.),
            (13,"keys",1,"t",2.8), (14,"planKeys",2,"t",2.4),
            (18,"keys",1,"t",2.4), (19,"planKeys",2,"t",3.4),
            (20,"keys",1,"offset",[0, 1.4, 1.6]), (21,"planKeys",0,"t",True),
        ):
            with self.subTest(step=i,source=source), self.assertRaises(ValueError):
                rows = fixture()
                rows[i][source][index][field] = bad
                lab.verify(rows)


if __name__ == "__main__":
    unittest.main()
