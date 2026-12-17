"""Check the optional timing contract without opening a desktop or Editor."""
import json
import unittest

import animator_input as driver


def log(timing=False, retention=False):
    lines = []

    def click(name):
        data = dict(id="cs-trigger-" + name, x=24, y=25, viewport=[0, 0, 52, 50])
        lines.append("MAGS_ANIMATOR_CLICK " + json.dumps(data))

    for controls, step, stage, cues in driver.STEPS:
        for control in controls:
            click(control)
        state = dict(step=step, stage=stage, cues=cues, dirty=bool(cues), shot="gate",
                     diskCurrent=True, busy=False, built=False)
        if timing and cues:
            state["stagedMs"] = 5000
        lines.append("MAGS_ANIMATOR_STATE " + json.dumps(state))
        if step == "filled" and retention:
            lines.extend("MAGS_ANIMATOR_RETENTION " + name for name in driver.RETENTION)
        if step == "filled" and timing:
            for name, target, local, ms, key in [
                    ("open", "timing", .625, 2625, 0),
                    ("forward", "frame-next", .6583333333333333, 2658, 0),
                    ("undo", None, .625, 2625, 0),
                    ("redo", None, .6583333333333333, 2658, 0),
                    ("back", "frame-prev", .625, 2625, 0),
                    ("first", "key-prev", 0.0, 2000, 1),
                    ("last", "key-next", 3.0, 5000, 2)]:
                if target:
                    click(target)
                data = dict(step=name, shot=local, timelineMs=ms, key=key, dirty=False,
                            controllerChecked=False, enabled=[key != 1, key != 2] * 2)
                lines.append("MAGS_ANIMATOR_TIMING " + json.dumps(data))
    return "\n".join(lines + ["MAGS_ANIMATOR_DONE"])


class Timing(unittest.TestCase):
    def test_independent_legacy_and_opt_in_replays(self):
        original = driver.verify(log())
        driver.verify(log(retention=True), retention=True)
        aligned = driver.verify(log(timing=True), timing=True)
        self.assertEqual(aligned["clicks"], original["clicks"] + 5)
        self.assertEqual(aligned["timingChecks"], 7)
        self.assertEqual(aligned["stagedTriggerMs"], 5000)
        with self.assertRaises(ValueError):
            driver.verify(log(timing=True))
        with self.assertRaises(ValueError):
            driver.verify(log(), timing=True)
        with self.assertRaises(ValueError):
            driver.verify(log(timing=True), timing=True, retention=True)

    def test_wrong_undo_wrong_shot_and_stale_timing_rejected(self):
        trace = log(timing=True)
        for before, after in [
            ('"timelineMs": 2658', '"timelineMs": 2657'),
            ('"shot": 0.625', '"shot": 2.625'),
            ('"step": "undo"', '"step": "redo"'),
            ('"key": 2', '"key": 1'),
            ('"stagedMs": 5000', '"stagedMs": 2625'),
            ('"enabled": [false, true, false, true]', '"enabled": [true, true, true, true]'),
            ('"controllerChecked": false', '"controllerChecked": true'),
            ('"cs-trigger-key-next"', '"cs-trigger-review"'),
            ('"x": 24', '"x": 123'),
            ('MAGS_ANIMATOR_DONE', 'MAGS_ANIMATOR_DONE\nMAGS_ANIMATOR_BLOCKED save'),
        ]:
            with self.subTest(before=before):
                self.assertIn(before, trace)
                with self.assertRaises(ValueError):
                    driver.verify(trace.replace(before, after, 1), timing=True)


if __name__ == "__main__":
    unittest.main()
