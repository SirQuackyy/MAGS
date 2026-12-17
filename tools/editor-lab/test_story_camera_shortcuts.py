"""Disconnected keyboard receipt tests only. Never dispatch desktop input."""
from copy import deepcopy
import unittest
from story_camera_cues import verify


def receipts():
    order = ("voice open previous first next held-cue ime-cue palette field-frame query choose menu back "
             "held-insert insert occupied stationary forward move undo animation signal capture redo discard finish").split()
    events = ("click-voice click-camera alt-left alt-left alt-right alt-right alt-right ctrl-k shift-right "
              "type enter menu-previous shift-left k k k shift-k shift-right shift-k ctrl-z alt-right "
              "alt-left observe ctrl-shift-z escape observe").split()
    cues = [[0, "Dialogue", "Line.beacon_lit", 2.517], [1, "Audio", "beacon_lit", 2.517],
            [2, "Signals", "Light", 2.517], [3, "Animation", "Lamp", 3.3]]
    cue_ids = [None, None, 1, 0, 0, 1, 1, 1, 1, 1, 1, 2, 1] + [None]*8 + [3, 2, 2, None, None]

    def keys(*times):
        return [dict(t=t, offset=[0, 1.6, 1.4]) for t in times]

    rows = []
    for i, (step, event, cue) in enumerate(zip(order, events, cue_ids)):
        active = 2 <= i <= 24
        dirty = 15 <= i <= 24
        moved = i in (19, 24)
        field = 8 <= i <= 10
        cursor = None
        if active:
            cursor = cues[cue][-1] - 2.4 if cue is not None else .1 if i <= 17 else 4/30
        rows.append(dict(before=step, scene=True, playing=False, field=field, input=event,
                         windowActive=True, root=not field, palette=field, held=i in (5, 13),
                         preferText=i == 6, busy=False, stale=False, shot=int(i > 0), notice=None,
                         waveforms=1, count=7 if active else None, active=active, cursor=cursor,
                         source=["Audio", 2.517] if i else None, cue=cues[cue] if cue is not None else None,
                         selected=int(dirty) if active else None, dirty=dirty if active else None,
                         undo=(2 if moved else int(dirty)) if active else None,
                         redo=int(20 <= i <= 23) if active else None,
                         paletteKeys="Option+→" if i == 10 else None,
                         menu="Previous cue in camera shot    Option+←" if i == 11 else None,
                         keys=(keys(0, 4/30 if moved else .1, 5) if dirty else keys(0, 5)) if active else None,
                         planKeys=keys(0, .4, .533 if moved else .5, 5.4) if dirty else keys(0, 5.4)))
    return rows


class ShortcutTests(unittest.TestCase):
    def test_only_this_path_and_order(self):
        rows = receipts()
        self.assertEqual(len(rows), 26)
        verify(rows, shortcuts=True)
        for bad in [rows[:-1], rows[1:], rows[:5] + rows[4:], rows[::-1]]:
            with self.assertRaises(ValueError):
                verify(bad, shortcuts=True)
        for mode in ({}, {"frames": True}, {"frames": True, "shortcuts": True}):
            with self.assertRaises(ValueError):
                verify(rows, **mode)

    def test_field_menu_and_disabled_states(self):
        rows = receipts()
        for index, key, bad in [
            (0, "windowActive", False), (2, "root", False), (3, "cue", rows[2]["cue"]),
            (5, "held", False), (6, "preferText", False), (7, "input", "k"),
            (8, "field", False), (8, "root", True), (9, "cursor", 4/30),
            (10, "paletteKeys", "Option+←"), (11, "menu", None), (12, "cue", rows[3]["cue"]),
            (13, "held", False), (14, "dirty", True), (15, "keys", rows[14]["keys"]),
            (16, "notice", "Failed"), (17, "undo", 2), (18, "cursor", .100),
            (19, "planKeys", rows[18]["planKeys"]), (20, "redo", 0), (21, "cue", None),
            (22, "selected", 0), (23, "redo", 0), (24, "dirty", False),
            (24, "stale", True), (25, "planKeys", rows[19]["planKeys"]),
        ]:
            with self.subTest(index=index, key=key), self.assertRaises(ValueError):
                selected = deepcopy(rows)
                selected[index][key] = bad
                verify(selected, shortcuts=True)


if __name__ == "__main__":
    unittest.main()
