"""Offline verifier checks. This does not start GPUI or establish native acceptance."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

import pinned_rgba
import review_scene as review


class ReviewScene(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.lab = root / "lab"
        scene, asset = root / "scene.png", root / "asset.png"
        scene.write_bytes(pinned_rgba.png(0))
        asset.write_bytes(pinned_rgba.png(1))
        review.create(self.lab, scene, asset)
        self.rows = []
        for i, step in enumerate(("sample", "dock", "saved", "expand", "dock-key", "expand-key", "restore", "finish")):
            dock = step in {"saved", "expand", "expand-key", "finish"}
            self.rows.append(dict(before=step, docked=dock, cached=i >= 3, pinned=i != 0,
                                  scene=[0, 100, 585, 320] if dock and i >= 3 else None,
                                  canvas=[757, 148, 423, 534] if dock else [217, 148, 695, 559],
                                  sceneFocus=False, layout=True, sameImage=True, sameLoad=True,
                                  asset=review.digest(asset.read_bytes()), zoom=1, pan=[0, 0]))

    def verify(self, rows):
        return review.check(self.lab, "".join("MAGS_REVIEW_PANE " + json.dumps(r) + "\n" for r in rows))

    def test_side_and_lower_docks_keep_the_preview(self):
        self.assertEqual(self.verify(self.rows)["observations"], 8)
        for row in self.rows:
            if row["docked"]:
                row["canvas"] = [166, 420, 527, 225]
        self.assertEqual(self.verify(self.rows)["docked"], (527, 225))

    def test_reject_another_load_stale_geometry_and_reset_controls(self):
        for field, value in (("sameLoad", False), ("sameImage", False), ("sceneFocus", True),
                             ("layout", False), ("canvas", [756, 148, 422, 534]), ("scene", None),
                             ("pinned", False), ("asset", "old"), ("pan", [11, 0]),
                             ("scene", [180, 120, 700, 210]), ("docked", False)):
            rows = copy.deepcopy(self.rows)
            rows[-1][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.verify(rows)
        with self.assertRaises(ValueError):
            self.verify(self.rows[:-1])
        (self.lab / review.ASSET).write_bytes(pinned_rgba.png(2))
        with self.assertRaisesRegex(ValueError, "changed"):
            self.verify(self.rows)
