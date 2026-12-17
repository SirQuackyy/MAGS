"""Verifier regressions only. No native process, Editor, or script writes."""
import copy
import json
from pathlib import Path
import re
import tempfile
import unittest

import story_camera_easing as trial


def trace():
    rows = []
    for step in trial.STEPS:
        slot = step[1]
        xy = [{1:320, 2:350, 7:380}.get(slot, 410), 525] if type(slot) is int else None
        rows.append(copy.deepcopy(dict(trial.expected(step), xy=xy, viewport=[1250, 830])))
    return rows


class EasingTrial(unittest.TestCase):
    def test_reference_and_order_match_native_driver(self):
        source = (Path(__file__).resolve().parents[2] /
                  "crates/gamedev-studio/src/app/cutscenes/transport/trim/camera/ease_replay.rs").read_text()
        steps = re.findall(r'\("([a-z-]+)", (?:Click\((\d+)\)|Key\("([^"]+)"\)|Observe)\)', source)
        self.assertEqual([(name, int(slot) if slot else key or None) for name, slot, key in steps],
                         [(name, action) for name, action, *_ in trial.STEPS])
        rows = trace()
        trial.verify(rows)
        self.assertEqual(sum(type(s[1]) is int for s in trial.STEPS), 12)
        with self.assertRaises(ValueError):
            trial.verify(rows[:-1])
        with self.assertRaises(ValueError):
            trial.verify(rows[:3] + rows[4:5] + rows[3:4] + rows[5:])

    def test_wrong_interpolation_insert_and_draft_history_rejected(self):
        for i, change in ((2, dict(sample=[2., 1., 8.])), (4, dict(sample=trial.QUARTER)),
                          (5, dict(eased=True)), (10, dict(eased=True)), (11, dict(pair=0)),
                          (13, dict(redo=0)), (14, dict(cursor=.6)), (16, dict(selected=1))):
            rows = trace()
            rows[i]["draft"].update(change)
            with self.assertRaises(ValueError):
                trial.verify(rows)
        rows = trace()
        rows[10]["keys"][1]["offset"] = [2., 1., 8.]
        with self.assertRaises(ValueError):
            trial.verify(rows)
        rows = trace()
        rows[-1]["keys"] = rows[-2]["keys"]
        with self.assertRaises(ValueError):
            trial.verify(rows)

    def test_hidden_reused_or_inactive_target_rejected(self):
        for i, change in ((1, dict(xy=[12, 815])), (3, dict(windowActive=False)), (5, dict(scene=False)),
                          (6, dict(xy=[320, 525])), (10, dict(xy=[float("nan"), 300])),
                          (11, dict(xy=[50, 55])), (16, dict(action="ctrl-s"))):
            rows = trace()
            rows[i].update(change)
            with self.assertRaises(ValueError):
                trial.verify(rows)

    def test_missing_completion_or_abort_never_counts(self):
        rows = trace()
        with tempfile.TemporaryDirectory() as folder:
            log = Path(folder)/"trace"
            body = "".join(f"{trial.PREFIX} {json.dumps(row)}\n" for row in rows)
            done = trial.PREFIX + "_DONE\n"
            for text in (body, body + done*2, body + trial.PREFIX + "_ABORT focus\n" + done):
                log.write_text(text)
                with self.assertRaises(ValueError):
                    trial.parse(log)
            log.write_text(body + done)
            trial.verify(trial.parse(log))


if __name__ == "__main__":
    unittest.main()
