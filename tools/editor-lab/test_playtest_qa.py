import json
from pathlib import Path
import tempfile
import unittest

import playtest_qa as lab

HEAD = "a" * 40


def trace():
    rows = []
    for stage, selected, target in lab.STEPS:
        detail = {
            3: {"key": "W", "down": True, "head": HEAD},
            5: {"names": ["Fixture.LightEnabled"], "counts": [7, 1, 0, 0], "alert": True,
                "head": HEAD, "candidate": "Git aaaaaaaaaaaa"},
            6: {"names": ["Fixture.ChangedCheckout"], "counts": [7, 1, 0, 0], "alert": True,
                "head": None, "candidate": "Unpinned · Git changed"},
        }.get(selected)
        row = dict(stage=stage, before=selected, target=target, link={3: 5, 5: 3}.get(selected),
                   detail=detail, events=6, connected=False, busy=False, capture=False,
                   click=stage != "done", center=[201, 240.5], size=[108, 23])
        rows.append(lab.PREFIX + json.dumps(row))
    return "\n".join([*rows, "MAGS_QA_DONE"])


class Checks(unittest.TestCase):
    def test_real_disposable_git_revisions_and_no_project(self):
        with tempfile.TemporaryDirectory() as path:
            out = Path(path) / "Fresh"
            root, env = lab.prepare(out)
            self.assertNotEqual(env["MAGS_QA_HEAD"], env["MAGS_QA_PRIOR"])
            self.assertFalse((root / "ProjectSettings").exists())
            self.assertFalse((root / "Library").exists())
            files = lab.snapshot(root)
            self.assertEqual(files, lab.snapshot(root))
            with self.assertRaises(ValueError):
                lab.prepare(out)
            (root / "Assets/fixture.txt").write_text("changed")
            self.assertNotEqual(files, lab.snapshot(root))
            (root / "bad").symlink_to(root / "missing")
            with self.assertRaises(ValueError):
                lab.snapshot(root)

    def test_full_trace_and_exact_sha(self):
        self.assertEqual(len(lab.verify(trace(), HEAD)), 6)
        with self.assertRaises(ValueError):
            lab.verify(trace(), HEAD[:-1] + "b")

    def test_reject_unsupported_or_hidden_dispatch_and_repeated_steps(self):
        for changed in (trace() + "\nMAGS_QA_FORBIDDEN", trace() + "\nMAGS_RECEIPT",
                        trace().replace('"connected": false', '"connected": true'),
                        trace().replace('"click": true', '"click": false'),
                        trace().replace('"disabled"', '"stale"'),
                        trace().replace('"size": [108, 23]', '"size": [0, 1]')):
            with self.assertRaises(ValueError):
                lab.verify(changed, HEAD)

    def test_reject_stale_association_unconfirmed_or_unbounded_data(self):
        for changed in (trace().replace('"link": null', '"link": 3'),
                        trace().replace('"alert": true', '"alert": false'),
                        trace().replace('"before": 3', '"before": 2'),
                        trace().replace('"head": null', f'"head": "{HEAD}"'),
                        trace().replace("Fixture.LightEnabled", "Fixture.Previous"),
                        trace().replace("[7, 1, 0, 0]", "[8, 0, 0, 0]"),
                        trace() + "\nomit fixture frames"):
            with self.assertRaises(ValueError):
                lab.verify(changed, HEAD)


if __name__ == "__main__":
    unittest.main()
