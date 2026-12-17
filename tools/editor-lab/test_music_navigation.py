import copy
import json
from pathlib import Path
import tempfile
import unittest

import music_navigation as lab


def observations():
    """Independent action-by-action trace, including first and last boundaries."""
    row = dict(layer=None, lanes={}, intensity=50, pending=False, confirm=False, focus=False, tabs=0,
               editing=False, field=False, marked=False, text="", player=False)
    rows = []
    for step in lab.STEPS:
        row.update(after=step, tabs=0)
        if step in ("focus", "refocus"):
            row.update(focus=True, tabs=2, field=False)
        elif step == "first":
            row["layer"] = "pads"
        elif step == "mute":
            row["lanes"]["pads"] = [True, False]
        elif step in ("next", "previous"):
            row["layer"] = "melody"
        elif step == "solo":
            row["lanes"]["melody"] = [False, True]
        elif step == "held-next":
            row["layer"] = "percussion"
        elif step == "up":
            row["intensity"] += 5
        elif step == "held-left":
            row["intensity"] -= 5
        elif step in ("arm-space", "rearm", "space", "escape"):
            row["pending"] = not row["pending"]
        elif step == "open-field":
            row.update(editing=True, field=True, focus=False)
        elif step == "compose":
            row.update(text="音", marked=True)
        elif step == "unmark":
            row["marked"] = False
        elif step == "cancel-field":
            row.update(editing=False, field=False, focus=True, text="")
        elif step in ("confirm", "dismiss"):
            row["confirm"] = not row["confirm"]
        elif step in ("back-tab", "leave"):
            row["focus"] = False
        rows.append(copy.deepcopy(row))
    return rows


def trace(rows):
    return "\n".join([lab.PREFIX + json.dumps(row) for row in rows] + ["MAGS_MUSIC_KEYS_DONE"])


class MusicNavigation(unittest.TestCase):
    def test_new_lab_only(self):
        with tempfile.TemporaryDirectory() as temp:
            out = Path(temp) / "keyboard"
            root, env = lab.prepare(out, 3)
            self.assertEqual(env["MAGS_DISABLE_STREAM"], "1")
            self.assertEqual(env["MAGS_CHECK_INPUT"], "music-navigation")
            self.assertEqual(env["MAGS_MUSIC_HOLD"], "3")
            self.assertEqual(len(lab.snapshot(root)), 4)
            with self.assertRaises(ValueError):
                lab.prepare(out, 3)
            (root / "escape").symlink_to(out)
            with self.assertRaises(ValueError):
                lab.snapshot(root)

    def test_sequence_matches_native_steps(self):
        import re
        driver = Path(__file__).resolve().parents[2] / "crates/gamedev-studio/src/app/music/navigation_check.rs"
        source = driver.read_text().split("const STEPS: &[&str] = &[", 1)[1].split("];", 1)[0]
        self.assertEqual(re.findall(r'"([^"]+)"', source), lab.STEPS)
        rows = observations()
        self.assertEqual(len(lab.verify(trace(rows))), 39)
        self.assertEqual(lab.verify(trace(rows)), rows)

    def test_negative_receipts(self):
        for step, change in [
            ("focus", dict(tabs=0)), ("empty-m", dict(layer="pads")), ("mute", dict(lanes={})),
            ("held-s", dict(lanes={})), ("held-next", dict(layer="melody")),
            ("ime-next", dict(layer="percussion")), ("held-space", dict(pending=False)),
            ("space", dict(pending=True)), ("late-space", dict(pending=False)),
            ("ime-escape", dict(pending=False)), ("escape", dict(pending=True)),
            ("compose", dict(text="m")), ("text-tab", dict(marked=False)),
            ("cancel-field", dict(field=True)), ("cancel-field", dict(focus=False)),
            ("cancel-field", dict(text="音")), ("back-tab", dict(focus=True)),
            ("refocus", dict(tabs=0)), ("confirm-next", dict(layer="percussion")), ("outside", dict(focus=True)),
            ("done", dict(player=True)), ("done", dict(pending=0)),
        ]:
            with self.subTest(step=step), self.assertRaises(ValueError):
                rows = observations()
                rows[lab.STEPS.index(step)].update(change)
                lab.verify(trace(rows))

    def test_unexpected_activity(self):
        rows = observations()
        for bad in (trace(rows[:-1]), trace(rows + [rows[-1]]), trace(rows) + "\nMAGS_QA_FORBIDDEN",
                    "MAGS_RECEIPT\n" + trace(rows), trace(rows) + "\nMAGS_MUSIC_KEYS_ABORT"):
            with self.assertRaises(ValueError):
                lab.verify(bad)
