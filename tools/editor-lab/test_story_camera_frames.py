"""Offline checks for the optional camera frame replay receipts. No GUI or Editor."""
import copy
import unittest

from story_camera_cues import verify


def receipts():
    # Independent authored times and projected Unity milliseconds. A seek changes neither.
    steps = ["voice", "open", "subframe-back", "insert", "draft-next", "move", "undo",
             "undo-back", "undo-next", "frame-preview", "redo-back", "redo", "discard", "finish"]
    cursors = [None, None, .117, .1, .1, 4/30, 4/30, 4/30, .1, 4/30, 4/30, .1, 4/30, None]
    arrow = {2: False, 4: True, 7: False, 8: True, 10: False}

    def keys(times):
        return [dict(t=t, offset=[0., 1.6, 1.4]) for t in times]

    rows = []
    for i, (step, cursor) in enumerate(zip(steps, cursors)):
        active, custom, moved = 2 <= i < 13, 4 <= i < 13, i in (6, 12)
        edit = [0, 4/30 if moved else .1, 5] if custom else [0, 5]
        clip = [0, .4, .533 if moved else .5, 5.4] if custom else [0, 5.4]
        hit = (dict(forward=arrow[i], xy=[757 if arrow[i] else 620, 320],
                    rulerLeft=670, rulerTop=345, cueLeft=772) if i in arrow else None)
        rows.append(dict(before=step, scene=True, shot=int(i>0), waveforms=1, playing=False, stale=False,
                         source=["Audio", 2.517] if i else None, active=active, count=7 if active else None,
                         cue=[1, "Audio", "beacon_lit", 2.517] if i == 2 else None, cursor=cursor,
                         keys=keys(edit) if active else None, planKeys=keys(clip), busy=False, notice=None,
                         dirty=custom if active else None, selected=int(custom) if active else None,
                         undo=(2 if moved else int(custom)) if active else None, palette=False,
                         redo=int(7 <= i <= 11) if active else None, windowActive=True, viewport=[1180, 740],
                         frameHit=hit, badge=("F 3+" if i == 2 else f"F {round(cursor*30)}") if active else None))
    return rows


class StepProof(unittest.TestCase):
    def test_frame_path_only(self):
        rows = receipts()
        verify(rows, frames=True)
        for invalid in (rows[:-1], rows[:7]+rows[6:], rows[::-1]):
            with self.assertRaises(ValueError):
                verify(invalid, frames=True)
        with self.assertRaises(ValueError):
            verify(rows)

    def test_no_bypass_or_altered_history(self):
        rows = receipts()
        for i, key, value in [
            (2, "badge", "F 4"), (2, "windowActive", False), (2, "frameHit", None),
            (3, "cursor", .117), (4, "stale", True), (5, "selected", 0), (7, "redo", 0),
            (8, "undo", 2), (8, "keys", rows[6]["keys"]), (10, "planKeys", rows[6]["planKeys"]),
            (11, "cursor", 4/30), (12, "keys", rows[10]["keys"]), (13, "dirty", True),
        ]:
            with self.subTest(index=i, key=key):
                altered = copy.deepcopy(rows)
                altered[i][key] = value
                with self.assertRaises(ValueError):
                    verify(altered, frames=True)

    def test_rejects_wrong_arrow_and_clipped_or_nonfinite_targets(self):
        for change in [dict(forward=True), dict(xy=[620, 725]), dict(xy=[757, 320]),
                       dict(xy=[620, float("nan")]), dict(rulerLeft=900), dict(rulerTop=315)]:
            with self.subTest(change=change):
                rows = receipts()
                rows[2]["frameHit"].update(change)
                with self.assertRaises(ValueError):
                    verify(rows, frames=True)


if __name__ == "__main__":
    unittest.main()
