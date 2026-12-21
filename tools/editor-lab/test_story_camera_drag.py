"""Only synthetic logs and files. No GPUI, editor, inputs, or actual project."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import story_camera_drag as lab


def fixture():
    # Screen-space points measured against a synthetic 492 px wide camera graph.
    positions = {
        "open": [220, 80], "seek": [346, 208], "insert": [140, 115],
        "time-down": [346, 238], "time-first": [366, 238], "time-second": [406, 241],
        "time-up": [406, 241], "collision-down": [346, 238], "collision": [586, 238],
        "reject": [586, 238], "value-down": [346, 274], "value": [346, 258],
        "after-escape": [346, 258], "outside-down": [406, 238], "outside-move": [346, 238],
        "outside-up": [346, 196], "height-down": [406, 274], "height-first": [406, 266],
        "height-second": [406, 258], "height-up": [406, 258],
    }

    def keys(mid):
        path = [dict(t=t, offset=[0, 2.5, 10]) for t in (0, 2.4)]
        if mid:
            path.insert(1, dict(t=mid[0], offset=list(mid[1])))
        return path

    trace = []
    for step, undo, redo, mid, held, preview in lab.STEPS:
        active = undo is not None
        trace.append(dict(before=step, scene=True, held=held, undo=undo, redo=redo,
                          blocked=step == "reject", painted=bool(preview),
                          notice=lab.NEIGHBOR if step == "value-down" else None,
                          selected=int(bool(mid)) if active else None,
                          cursor=(mid[0] if mid else 1.2 if step == "insert" else 0) if active else None,
                          keys=keys(mid) if active else None, plan=keys(mid),
                          rect=[100, 200, 592, 328] if active else None,
                          viewport=[1280, 810], position=positions.get(step),
                          preview=keys(preview) if preview else None,
                          previewPlan=keys(preview) if preview else None))
    return trace


class DragTests(unittest.TestCase):
    def test_all_receipts(self):
        trace = fixture()
        self.assertEqual(len(trace), 28)
        lab.verify(trace)
        self.assertEqual(sum(r["painted"] for r in trace), 7)

    def test_bad_proof(self):
        for step, field, bad in [
            ("time-second", "painted", False), ("time-up", "previewPlan", None),
            ("time-up", "cursor", 1.5), ("undo-time", "undo", 3),
            ("collision", "position", [344, 237]), ("reject", "blocked", False),
            ("value-down", "notice", None), ("escape", "painted", False),
            ("after-escape", "held", True), ("redo-time", "redo", 0),
            ("outside-up", "position", [346, 238]), ("height-down", "cursor", 1.2),
            ("height-down", "position", [406, 238]), ("height-first", "position", [406, 274]),
            ("height-preview", "painted", False), ("height-up", "scene", False),
            ("undo-height", "undo", 4), ("redo-height", "redo", 0),
            ("discard", "selected", 0), ("finish", "cursor", 0),
        ]:
            with self.subTest(step=step, field=field), self.assertRaises(ValueError):
                trace = fixture()
                next(r for r in trace if r["before"] == step)[field] = bad
                lab.verify(trace)

    def test_wrong_channel_and_uncanceled_release(self):
        for step, field in [("time-up", "preview"), ("height-up", "previewPlan"),
                            ("height-down", "plan"), ("after-escape", "keys")]:
            with self.subTest(step=step, field=field), self.assertRaises(ValueError):
                trace = fixture()
                next(r for r in trace if r["before"] == step)[field][1]["offset"][0] += .1
                lab.verify(trace)

    def test_no_omission_or_abort(self):
        with TemporaryDirectory() as folder:
            path = Path(folder)/"input.log"
            lines = ["MAGS_KEY_DRAG "+json.dumps(r) for r in fixture()] + ["MAGS_KEY_DRAG_DONE"]
            path.write_text("\n".join(lines))
            lab.verify(lab.parse(path))
            for bad in (lines[1:], lines+lines, lines[:-1], lines+["MAGS_KEY_DRAG_ABORT motion"]):
                path.write_text("\n".join(bad))
                with self.assertRaises(ValueError):
                    lab.verify(lab.parse(path))

    def test_same_size_rewrite_cannot_pass_as_an_unsaved_gesture(self):
        with TemporaryDirectory() as folder:
            path = Path(folder)/"local.toml"
            path.write_bytes(b"one")
            before = lab.revision(path)
            path.write_bytes(b"two")
            self.assertNotEqual(before, lab.revision(path))


if __name__ == "__main__":
    unittest.main()
